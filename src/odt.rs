//! An OpenDocument text (odt, its template ott, and fodt that is one XML
//! file) read into `paper`: its paper, its paragraphs with the look each
//! stretch of them has, its lists, tables, pictures, notes, heads and feet.
//! Without GPUI.
//!
//! How a paragraph or a stretch of text looks is in the style it names: an
//! automatic one beside the text, or a named one in `styles.xml`, each over
//! the one it gives as its parent, and all over what the document says a
//! paragraph is like where no style does. The paper is that of the master
//! page a paragraph style names, which starts a page with it.
//!
//! The styles are read whole and at once. The text is read a block at a
//! time, as whoever lays it out takes it.

use std::{
    collections::HashMap,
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
    docx::{Letters, Setting, each},
    markdown::{in_letters, in_roman},
    markup::text_of,
    odf::Locked,
    odp::{colour, length, part_of, share},
    ooxml::{Package, decodable},
    paper::{
        Across, Align, Anchor, Block, Caps, Cell, Down, Edge, Item, Joined, Kept, Kind, Leading,
        MOST_BLOCKS, MOST_LETTERS, Paper, Paragraph, Picture, Place, Raise, Row, STRETCH, Section,
        Stop, Tab, Table,
    },
    slides::{BLACK, Element, Node, bullet_sign},
};

/// The most of a file that is one XML document that is read.
const MOST_XML: u64 = 48 << 20;
/// The most bytes of pictures written in the text of a file that are kept.
const MOST_KEPT: usize = 64 << 20;
/// The deepest a list counts.
const LEVELS: usize = 10;

const PARAGRAPH: &str = "style:paragraph-properties";
const LETTERS: &str = "style:text-properties";
const GRAPHIC: &str = "style:graphic-properties";

type Found<'t> = &'t Element<'t>;
type Counts = [Option<u64>; LEVELS];

/// Every style of a document, by its family and its name.
#[derive(Default)]
struct Book<'t> {
    named: HashMap<String, Found<'t>>,
    /// The automatic ones of the text, and those of the heads and feet.
    of_text: HashMap<String, Found<'t>>,
    of_margins: HashMap<String, Found<'t>>,
    /// What a family is like where no style says.
    usual: HashMap<String, Found<'t>>,
    /// How the headings are numbered.
    outline: Option<Found<'t>>,
    first_master: Option<Found<'t>>,
}

impl<'t> Book<'t> {
    fn index(&mut self, from: Option<Found<'t>>, into: usize) {
        for element in from.into_iter().flat_map(Element::elements) {
            let named = |attribute: &str| element.get(attribute);
            let key = match element.name {
                "style:style" => named("style:family")
                    .zip(named("style:name"))
                    .map(|(family, name)| format!("{family}/{name}")),
                "text:list-style" => named("style:name").map(|name| format!("list/{name}")),
                "style:page-layout" => named("style:name").map(|name| format!("layout/{name}")),
                "style:master-page" => {
                    self.first_master.get_or_insert(element);
                    named("style:name").map(|name| format!("master/{name}"))
                }
                "style:default-style" => {
                    if let Some(family) = named("style:family") {
                        self.usual.entry(family.into_owned()).or_insert(element);
                    }
                    None
                }
                "text:outline-style" => {
                    self.outline.get_or_insert(element);
                    None
                }
                _ => None,
            };
            let styles = match into {
                0 => &mut self.named,
                1 => &mut self.of_text,
                _ => &mut self.of_margins,
            };
            if let Some(key) = key {
                styles.entry(key).or_insert(element);
            }
        }
    }

    fn style(&self, margin: bool, family: &str, name: &str) -> Option<Found<'t>> {
        let key = format!("{family}/{name}");
        let own = if margin {
            &self.of_margins
        } else {
            &self.of_text
        };
        own.get(&key).or_else(|| self.named.get(&key)).copied()
    }

    /// A style, then the one it is made from, and so on.
    fn chain(&self, margin: bool, family: &str, name: &str) -> Vec<Found<'t>> {
        let mut chain = Vec::new();
        let mut next = self.style(margin, family, name);
        while let Some(style) = next {
            chain.push(style);
            if chain.len() >= 16 {
                break;
            }
            next = style
                .get("style:parent-style-name")
                .and_then(|parent| self.named.get(&format!("{family}/{parent}")).copied());
        }
        chain
    }
}

/// What the nearest style of a chain that says it says of one property.
fn said<'t>(chain: &[Found<'t>], kind: &str, name: &str) -> Option<std::borrow::Cow<'t, str>> {
    chain.iter().find_map(|style| style.child(kind)?.get(name))
}

fn long(element: &Element, name: &str) -> Option<f32> {
    element.get(name).and_then(|text| length(&text))
}

/// A line around something as a style writes it: "0.5pt solid #000000".
fn border(text: &str) -> Option<Edge> {
    let mut edge = Edge {
        colour: BLACK,
        width: 0.75,
        space: 0.,
    };
    let mut drawn = false;
    for word in text.split_whitespace() {
        if matches!(word, "none" | "hidden") {
            return None;
        }
        if let Some(width) = length(word) {
            edge.width = width.clamp(0.25, 12.);
            drawn = true;
        } else if let Some(ink) = colour(word) {
            edge.colour = ink;
        } else {
            drawn = true;
        }
    }
    drawn.then_some(edge)
}

/// The four lines and the four rooms inside them that properties say, in
/// the order left, top, right, bottom.
fn borders(properties: &Element) -> ([Option<Option<Edge>>; 4], [Option<f32>; 4]) {
    let mut edges = [None; 4];
    let mut rooms = [None; 4];
    const SIDES: [&str; 4] = ["left", "top", "right", "bottom"];
    if let Some(all) = properties.get("fo:border") {
        edges = [Some(border(&all)); 4];
    }
    if let Some(all) = long(properties, "fo:padding") {
        rooms = [Some(all); 4];
    }
    for (place, side) in SIDES.iter().enumerate() {
        if let Some(one) = properties.get(&format!("fo:border-{side}")) {
            edges[place] = Some(border(&one));
        }
        if let Some(one) = long(properties, &format!("fo:padding-{side}")) {
            rooms[place] = Some(one);
        }
    }
    (edges, rooms)
}

/// A fill as a style writes it: `None` where it says nothing, and nothing
/// where it says the ground shows through.
fn fill(properties: &Element) -> Option<Option<u32>> {
    let said = properties.get("fo:background-color")?;
    Some(colour(&said))
}

fn letters(properties: &Element, fonts: &HashMap<String, Arc<str>>, under: Option<f32>) -> Letters {
    let mut letters = Letters::default();
    let get = |name: &str| properties.get(name);
    if let Some(name) = get("style:font-name") {
        letters.family = Some(
            fonts
                .get(&*name)
                .cloned()
                .unwrap_or_else(|| Arc::from(&*name)),
        );
    } else if let Some(family) = get("fo:font-family") {
        let first = family.split(',').next().unwrap_or_default();
        let first = first.trim().trim_matches(['\'', '"']);
        if !first.is_empty() {
            letters.family = Some(Arc::from(first));
        }
    }
    if let Some(size) = get("fo:font-size") {
        letters.size = length(&size)
            .or_else(|| share(&size).map(|share| under.unwrap_or(12.) * share))
            .filter(|size| *size > 0.);
    }
    if let Some(weight) = get("fo:font-weight") {
        letters.bold =
            Some(weight == "bold" || weight.parse::<u32>().is_ok_and(|weight| weight >= 600));
    }
    if let Some(style) = get("fo:font-style") {
        letters.italic = Some(matches!(&*style, "italic" | "oblique"));
    }
    if let Some(line) = get("style:text-underline-style") {
        letters.underline = Some(line != "none");
    }
    if let Some(line) = get("style:text-line-through-style") {
        letters.struck = Some(line != "none");
    }
    if get("style:use-window-font-color").as_deref() == Some("true") {
        letters.colour = Some(BLACK);
    } else if let Some(ink) = get("fo:color").and_then(|ink| colour(&ink)) {
        letters.colour = Some(ink);
    }
    if let Some(ground) = fill(properties) {
        letters.highlight = Some(ground);
    }
    if let Some(position) = get("style:text-position") {
        let first = position.split_whitespace().next().unwrap_or_default();
        letters.raise = Some(match first {
            "super" => Raise::Above,
            "sub" => Raise::Below,
            first => match share(first) {
                Some(by) if by > 0. => Raise::Above,
                Some(by) if by < 0. => Raise::Below,
                _ => Raise::Level,
            },
        });
    }
    if let Some(variant) = get("fo:font-variant") {
        letters.caps = Some(if variant == "small-caps" {
            Caps::Small
        } else {
            Caps::Written
        });
    }
    if let Some(case) = get("fo:text-transform") {
        if case == "uppercase" {
            letters.caps = Some(Caps::All);
        } else if letters.caps.is_none() {
            letters.caps = Some(Caps::Written);
        }
    }
    if let Some(shown) = get("text:display") {
        letters.hidden = Some(shown == "none");
    }
    letters
}

/// How a paragraph is set as its properties say, and whether a page ends
/// after it.
fn setting(properties: &Element) -> (Setting, Option<bool>) {
    let mut setting = Setting::default();
    let get = |name: &str| properties.get(name);
    if let Some(align) = get("fo:text-align") {
        setting.align = Some(match &*align {
            "center" => Align::Centre,
            "end" | "right" => Align::Right,
            "justify" => Align::Both,
            _ => Align::Left,
        });
    }
    if let Some(all) = long(properties, "fo:margin") {
        setting.left = Some(all);
        setting.right = Some(all);
        setting.before = Some(all.max(0.));
        setting.after = Some(all.max(0.));
    }
    if let Some(left) = long(properties, "fo:margin-left") {
        setting.left = Some(left);
    }
    if let Some(right) = long(properties, "fo:margin-right") {
        setting.right = Some(right);
    }
    if let Some(first) = long(properties, "fo:text-indent") {
        setting.first = Some(first);
    }
    if let Some(before) = long(properties, "fo:margin-top") {
        setting.before = Some(before.max(0.));
    }
    if let Some(after) = long(properties, "fo:margin-bottom") {
        setting.after = Some(after.max(0.));
    }
    if let Some(line) = get("fo:line-height") {
        setting.leading = Some(match (share(&line), length(&line)) {
            (Some(times), _) if times > 0. => Leading::Times(times),
            (_, Some(exactly)) if exactly > 0. => Leading::Exactly(exactly),
            _ => Leading::Times(1.),
        });
    } else if let Some(least) = long(properties, "style:line-height-at-least") {
        setting.leading = Some(Leading::AtLeast(least));
    }
    if let Some(breaks) = get("fo:break-before") {
        setting.page_before = Some(breaks == "page");
    }
    if let Some(keeps) = get("fo:keep-with-next") {
        setting.with_next = Some(keeps == "always");
    }
    if let Some(keeps) = get("fo:keep-together") {
        setting.whole = Some(keeps == "always");
    }
    let alone = |name: &str| properties.number::<u32>(name);
    if let Some(lines) = alone("fo:widows").or(alone("fo:orphans")) {
        setting.widows = Some(lines >= 2);
    }
    if let Some(ground) = fill(properties) {
        setting.fill = Some(ground);
    }
    let (edges, rooms) = borders(properties);
    for (place, edge) in edges.into_iter().enumerate() {
        setting.edges[place] = edge.map(|edge| {
            edge.map(|edge| Edge {
                space: rooms[place].unwrap_or(0.).clamp(0., 31.),
                ..edge
            })
        });
    }
    if let Some(tight) = get("style:contextual-spacing") {
        setting.tight = Some(tight == "true");
    }
    if let Some(stops) = properties.child("style:tab-stops") {
        for stop in stops.all("style:tab-stop") {
            let Some(at) = long(stop, "style:position") else {
                continue;
            };
            let kind = match stop.get("style:type").as_deref() {
                Some("center") => Stop::Centre,
                Some("right" | "char") => Stop::Right,
                _ => Stop::Left,
            };
            let leader = match stop.get("style:leader-style").as_deref() {
                None | Some("none") => None,
                Some(_) => Some(
                    stop.get("style:leader-text")
                        .and_then(|text| text.chars().next())
                        .unwrap_or('.'),
                ),
            };
            setting.tabs.push((at, Some((kind, leader))));
        }
    }
    let after = get("fo:break-after").map(|breaks| breaks == "page");
    (setting, after)
}

/// A paragraph style with all it is made from under it.
#[derive(Default)]
struct Styled {
    letters: Letters,
    setting: Setting,
    /// The master page it starts a page with.
    master: Option<String>,
    page_after: bool,
    /// It says how far in it stands, over what a list would say.
    indented: bool,
    /// The list its paragraphs are in where the list names no style.
    list: Option<String>,
    kind: u32,
}

/// What stands before the items of one level of a list.
#[derive(Clone, Default)]
struct Level {
    /// The sign of a list that does not count.
    bullet: Option<String>,
    format: String,
    before: String,
    after: String,
    /// How many levels the number shows, this one with them.
    shown: usize,
    start: u64,
    left: Option<f32>,
    first: Option<f32>,
    tab: Option<f32>,
    /// A space follows the sign and not a tab, or nothing does.
    follow: Option<bool>,
    /// The room it adds before the paragraph, and the least width its sign
    /// has, where it is of the older kind.
    older: Option<(f32, f32)>,
    letters: Letters,
    symbols: Option<Arc<str>>,
}

fn written(count: u64, format: &str) -> String {
    match format {
        "a" => in_letters(count),
        "A" => in_letters(count).to_uppercase(),
        "i" => in_roman(count),
        "I" => in_roman(count).to_uppercase(),
        "" => String::new(),
        _ => count.to_string(),
    }
}

/// A list a paragraph is in.
#[derive(Clone)]
struct InList {
    style: Option<String>,
    /// How deep, from one.
    depth: usize,
    /// The paragraph is the first of its item, which has the sign.
    marked: bool,
}

struct Reader<'a, 't> {
    book: &'a Book<'t>,
    fonts: &'a HashMap<String, Arc<str>>,
    stop: &'a AtomicBool,
    /// Who takes what is read, a block or so at a time, and says whether
    /// to go on.
    sink: &'a mut dyn FnMut(&mut Paper) -> bool,
    paper: Paper,
    settled: HashMap<String, Rc<Styled>>,
    /// What is read is a head or a foot.
    margin: bool,
    /// How deep in tables and boxes what is read is.
    depth: usize,
    /// The text has begun.
    begun: bool,
    letters: usize,
    blocks: usize,
    full: bool,
    /// A space, or the start of a line, stands before what comes.
    spaced: bool,
    boxes: Vec<Block>,
    ended: Vec<Vec<Block>>,
    counts: Counts,
    by_style: HashMap<String, Counts>,
    by_name: HashMap<String, Counts>,
    outline: Counts,
    kept: usize,
}

impl<'t> Reader<'_, 't> {
    fn styled(&mut self, name: Option<&str>) -> Rc<Styled> {
        // A paragraph that names no style has the one every document has.
        let name = name.filter(|name| !name.is_empty()).unwrap_or("Standard");
        let key = format!("{}/{name}", u8::from(self.margin));
        if let Some(known) = self.settled.get(&key) {
            return known.clone();
        }
        let chain = self.book.chain(self.margin, "paragraph", name);
        let mut styled = Styled::default();
        let usual = self.book.usual.get("paragraph").copied();
        for (place, style) in usual.iter().chain(chain.iter().rev()).enumerate() {
            if let Some(properties) = style.child(LETTERS) {
                let said = letters(properties, self.fonts, styled.letters.size);
                styled.letters.with(&said);
            }
            if let Some(properties) = style.child(PARAGRAPH) {
                let (said, after) = setting(properties);
                // The tab stops of a style are all it has.
                if properties.child("style:tab-stops").is_some() {
                    styled.setting.tabs.clear();
                }
                styled.setting.with(&said);
                if let Some(after) = after {
                    styled.page_after = after;
                }
            }
            if place == 0 && usual.is_some() {
                continue;
            }
            if let Some(list) = style.get("style:list-style-name") {
                styled.list = Some(list.into_owned()).filter(|list| !list.is_empty());
            }
        }
        styled.master = chain
            .iter()
            .find_map(|style| style.get("style:master-page-name"))
            .map(|master| master.into_owned())
            .filter(|master| !master.is_empty());
        for style in &chain {
            let own = style.child(PARAGRAPH).is_some_and(|properties| {
                properties.get("fo:margin-left").is_some()
                    || properties.get("fo:text-indent").is_some()
            });
            if own {
                styled.indented = true;
                break;
            }
            if style.get("style:list-style-name").is_some() {
                break;
            }
        }
        let kind = chain
            .iter()
            .find(|style| {
                style
                    .get("style:name")
                    .is_some_and(|name| self.book.named.contains_key(&format!("paragraph/{name}")))
            })
            .and_then(|style| style.get("style:name"));
        styled.kind = kind.map_or(0, |name| {
            name.bytes()
                .fold(17u32, |sum, byte| sum.wrapping_mul(31) + u32::from(byte))
        });
        let styled = Rc::new(styled);
        self.settled.insert(key, styled.clone());
        styled
    }

    /// What a style of a stretch of text says, over what it is made from.
    fn spanned(&self, name: &str, under: Option<f32>) -> Letters {
        let mut all = Letters::default();
        for style in self.book.chain(self.margin, "text", name).iter().rev() {
            if let Some(properties) = style.child(LETTERS) {
                let said = letters(properties, self.fonts, all.size.or(under));
                all.with(&said);
            }
        }
        all
    }

    /// One level of a list style, or of the numbering of the headings.
    fn level(&self, style: Found<'t>, depth: usize) -> Option<Level> {
        let said = style.elements().find(|level| {
            level.number::<usize>("text:level") == Some(depth)
                && matches!(
                    level.name,
                    "text:list-level-style-bullet"
                        | "text:list-level-style-number"
                        | "text:outline-level-style"
                )
        })?;
        let mut level = Level {
            shown: said
                .number::<usize>("text:display-levels")
                .unwrap_or(1)
                .clamp(1, depth),
            start: said.number("text:start-value").unwrap_or(1),
            before: said
                .get("style:num-prefix")
                .unwrap_or_default()
                .into_owned(),
            after: said
                .get("style:num-suffix")
                .unwrap_or_default()
                .into_owned(),
            format: said
                .get("style:num-format")
                .unwrap_or_default()
                .into_owned(),
            ..Level::default()
        };
        if said.name == "text:list-level-style-bullet" {
            level.bullet = Some(
                said.get("text:bullet-char")
                    .unwrap_or_default()
                    .into_owned(),
            );
        }
        if let Some(name) = said.get("text:style-name") {
            level.letters = self.spanned(&name, None);
        }
        if let Some(properties) = said.child(LETTERS) {
            let own = letters(properties, self.fonts, None);
            level.symbols = own.family.clone();
            level.letters.with(&own);
        }
        if let Some(properties) = said.child("style:list-level-properties") {
            if let Some(aligned) = properties.child("style:list-level-label-alignment") {
                level.left = long(aligned, "fo:margin-left");
                level.first = long(aligned, "fo:text-indent");
                level.tab = long(aligned, "text:list-tab-stop-position");
                level.follow = match aligned.get("text:label-followed-by").as_deref() {
                    Some("space") => Some(true),
                    Some("nothing") => Some(false),
                    _ => None,
                };
            } else {
                level.older = Some((
                    long(properties, "text:space-before").unwrap_or(0.),
                    long(properties, "text:min-label-width").unwrap_or(0.),
                ));
            }
        } else if said.name != "text:outline-level-style" {
            level.older = Some((0., 0.));
        }
        Some(level)
    }

    /// Counts one more at a depth, and gives what the level writes for it.
    fn label(&self, style: Found<'t>, level: &Level, depth: usize, counts: &mut Counts) -> String {
        let at = depth.clamp(1, LEVELS) - 1;
        counts[at] = Some(match counts[at] {
            Some(count) => count + 1,
            None => level.start,
        });
        for below in &mut counts[at + 1..] {
            *below = None;
        }
        if let Some(sign) = &level.bullet {
            return bullet_sign(sign, level.symbols.as_deref());
        }
        if level.format.is_empty() {
            return String::new();
        }
        let mut label = level.before.clone();
        let from = depth - level.shown.min(depth);
        let mut any = false;
        for above in from..depth {
            let format = if above + 1 == depth {
                level.format.clone()
            } else {
                self.level(style, above + 1)
                    .map(|level| level.format)
                    .unwrap_or_default()
            };
            if format.is_empty() {
                continue;
            }
            if any {
                label.push('.');
            }
            any = true;
            label.push_str(&written(
                counts[above.min(LEVELS - 1)].unwrap_or(1),
                &format,
            ));
        }
        label.push_str(&level.after);
        label
    }

    fn count(&mut self, letters: usize) {
        self.letters += letters;
        if self.letters >= MOST_LETTERS || self.blocks >= MOST_BLOCKS {
            self.full = true;
        }
    }

    /// Hands over what was read so far. The reading ends where nobody
    /// wants more.
    fn flush(&mut self) {
        if !(self.sink)(&mut self.paper) {
            self.full = true;
        }
    }

    fn text(&mut self, piece: &str, look: &Letters, items: &mut Vec<Item>) {
        if piece.is_empty() || look.hidden == Some(true) {
            return;
        }
        self.count(piece.len());
        let look = look.look();
        match items.last_mut() {
            Some(Item::Text(before, known)) if *known == look => before.push_str(piece),
            _ => items.push(Item::Text(piece.to_string(), look)),
        }
    }

    /// Text as XML means it: what is between words is one space, however
    /// many spaces, tabs and line ends are written.
    fn words(&mut self, piece: &str, look: &Letters, items: &mut Vec<Item>) {
        let mut text = String::with_capacity(piece.len());
        for letter in piece.chars() {
            if matches!(letter, ' ' | '\t' | '\n' | '\r') {
                if !self.spaced {
                    text.push(' ');
                    self.spaced = true;
                }
            } else {
                text.push(letter);
                self.spaced = false;
            }
        }
        self.text(&text, look, items);
    }

    /// What stands in the lines of a paragraph.
    fn inline(&mut self, element: &Element, look: &Letters, items: &mut Vec<Item>) {
        for node in &element.children {
            let child = match node {
                Node::Text(words, true) => {
                    self.words(&crate::markup::decoded(words), look, items);
                    continue;
                }
                Node::Text(words, false) => {
                    self.words(words, look, items);
                    continue;
                }
                Node::Element(child) => child,
            };
            let shown = look.hidden != Some(true);
            match child.name {
                "text:span" => {
                    let mut inner = look.clone();
                    if let Some(name) = child.get("text:style-name") {
                        inner.with(&self.spanned(&name, look.size));
                    }
                    self.inline(child, &inner, items);
                }
                // A link that names no style has the one links are given.
                "text:a" => {
                    let name = child.get("text:style-name");
                    let name = name.as_deref().unwrap_or("Internet_20_link");
                    let mut inner = look.clone();
                    inner.with(&self.spanned(name, look.size));
                    self.inline(child, &inner, items);
                }
                "text:s" => {
                    let spaces = child.number::<usize>("text:c").unwrap_or(1).clamp(1, 200);
                    self.text(&" ".repeat(spaces), look, items);
                    self.spaced = true;
                }
                "text:tab" if shown => {
                    items.push(Item::Tab(look.look()));
                    self.spaced = true;
                }
                "text:line-break" if shown => {
                    items.push(Item::Line);
                    self.spaced = true;
                }
                "text:note" if shown => self.note(child, look, items),
                "text:page-number" if self.margin && shown => {
                    items.push(Item::PageNumber(look.look()));
                    self.spaced = false;
                }
                "text:page-count" if self.margin && shown => {
                    items.push(Item::PageCount(look.look()));
                    self.spaced = false;
                }
                "draw:frame" if shown => self.frame(child, items),
                "draw:custom-shape" | "draw:rect" | "draw:ellipse" | "draw:g" if shown => {
                    self.shape(child, items);
                }
                "office:annotation"
                | "office:annotation-end"
                | "text:tracked-changes"
                | "text:ruby-text"
                | "text:note-body"
                | "draw:a"
                | "draw:line"
                | "draw:connector"
                | "draw:control" => {}
                _ => self.inline(child, look, items),
            }
        }
    }

    fn note(&mut self, element: &Element, look: &Letters, items: &mut Vec<Item>) {
        let sign = element
            .child("text:note-citation")
            .map(|sign| sign.text().trim().to_string())
            .unwrap_or_default();
        let Some(body) = element.child("text:note-body") else {
            return;
        };
        let (boxes, spaced) = (std::mem::take(&mut self.boxes), self.spaced);
        self.depth += 1;
        let mut blocks = Vec::new();
        self.blocks(body, None, &mut blocks);
        self.depth -= 1;
        self.boxes = boxes;
        self.spaced = spaced;
        // The sign of a note stands before its text, and a tab after it.
        if let Some(Block::Paragraph(first)) = blocks.first_mut() {
            let mark = first.mark.clone();
            first.items.insert(0, Item::Tab(mark.clone()));
            first.items.insert(0, Item::Text(sign.clone(), mark));
        }
        let mut raised = look.clone();
        raised.raise = Some(Raise::Above);
        self.text(&sign, &raised, items);
        self.spaced = false;
        if element.get("text:note-class").as_deref() == Some("endnote") {
            self.ended.push(blocks);
        } else {
            self.paper.notes.push(blocks);
            items.push(Item::Note(self.paper.notes.len() - 1));
        }
    }

    /// Where a frame that is not in the line stands.
    fn placed(&self, frame: &Element) -> Place {
        let anchor = frame.get("text:anchor-type");
        if anchor.as_deref() == Some("as-char") {
            return Place::Inline;
        }
        let chain = frame
            .get("draw:style-name")
            .map(|name| self.book.chain(self.margin, "graphic", &name))
            .unwrap_or_default();
        let get = |name: &str| said(&chain, GRAPHIC, name);
        let x = long(frame, "svg:x").unwrap_or(0.);
        let y = long(frame, "svg:y").unwrap_or(0.);
        let on_page = |rel: Option<std::borrow::Cow<str>>| rel.as_deref() == Some("page");
        let across = match get("style:horizontal-pos").as_deref() {
            Some("center") => Across::Centre,
            Some("right" | "outside") => Across::Right,
            Some("from-left" | "from-inside") if on_page(get("style:horizontal-rel")) => {
                Across::OnPage(x)
            }
            Some("from-left" | "from-inside") => Across::At(x),
            _ => Across::Left,
        };
        if get("style:wrap").as_deref() != Some("run-through") {
            return Place::Apart(across);
        }
        let down = match get("style:vertical-rel").as_deref() {
            Some("page") => Down::Page(y),
            Some("page-content") => Down::Body(y),
            _ => Down::Line(y),
        };
        Place::Over {
            across,
            down,
            behind: get("style:run-through").as_deref() == Some("background"),
        }
    }

    /// A box of text as a table of one cell, which stands before its
    /// paragraph.
    fn boxed(&mut self, frame: &Element, content: &Element, wide: f32) {
        let chain = frame
            .get("draw:style-name")
            .map(|name| self.book.chain(self.margin, "graphic", &name))
            .unwrap_or_default();
        let mut cell = Cell {
            insets: [0.; 4],
            ..Cell::default()
        };
        for style in chain.iter().rev() {
            let Some(properties) = style.child(GRAPHIC) else {
                continue;
            };
            if let Some(ground) = fill(properties) {
                cell.fill = ground;
            }
            let (edges, rooms) = borders(properties);
            for place in 0..4 {
                if let Some(edge) = edges[place] {
                    cell.edges[place] = edge;
                }
                if let Some(room) = rooms[place] {
                    cell.insets[place] = room.clamp(0., 72.);
                }
            }
        }
        let (waiting, spaced) = (std::mem::take(&mut self.boxes), self.spaced);
        self.depth += 1;
        self.blocks(content, None, &mut cell.blocks);
        self.depth -= 1;
        self.boxes = waiting;
        self.spaced = spaced;
        if cell.blocks.is_empty() {
            return;
        }
        let (indent, align) = match self.placed(frame) {
            Place::Apart(Across::Centre)
            | Place::Over {
                across: Across::Centre,
                ..
            } => (0., Align::Centre),
            Place::Apart(Across::Right)
            | Place::Over {
                across: Across::Right,
                ..
            } => (0., Align::Right),
            Place::Apart(Across::At(x))
            | Place::Over {
                across: Across::At(x),
                ..
            } => (x, Align::Left),
            _ => (0., Align::Left),
        };
        self.boxes.push(Block::Table(Table {
            columns: vec![if wide >= 12. { wide } else { 144. }],
            rows: vec![Row {
                cells: vec![cell],
                ..Row::default()
            }],
            indent,
            align,
            share: 0.,
            goes_on: false,
        }));
    }

    fn frame(&mut self, frame: &Element, items: &mut Vec<Item>) {
        let wide = long(frame, "svg:width").unwrap_or(0.);
        let tall = long(frame, "svg:height").unwrap_or(0.);
        if let Some(content) = frame.child("draw:text-box") {
            let least = long(content, "fo:min-width").unwrap_or(0.);
            self.boxed(frame, content, wide.max(least));
            return;
        }
        if wide < 1. || tall < 1. {
            return;
        }
        for image in frame.all("draw:image") {
            let kept = if let Some(part) = image
                .get("xlink:href")
                .and_then(|link| part_of(&link))
                .filter(|part| decodable(part))
            {
                Some(Kept::Part(part))
            } else if let Some(data) = image.child("office:binary-data") {
                let bytes = from_base64(&data.text());
                (pictured(&bytes) && self.kept + bytes.len() <= MOST_KEPT).then(|| {
                    self.kept += bytes.len();
                    Kept::Bytes(Arc::from(bytes))
                })
            } else {
                None
            };
            let Some(kept) = kept else {
                continue;
            };
            if let Some(file) = self.paper.picture(kept, [0.; 4], wide) {
                items.push(Item::Picture(Picture {
                    file,
                    wide,
                    tall,
                    place: self.placed(frame),
                }));
                self.spaced = false;
            }
            return;
        }
    }

    /// A drawn shape keeps the text written in it.
    fn shape(&mut self, shape: &Element, items: &mut Vec<Item>) {
        if shape.name == "draw:g" {
            for child in shape.elements() {
                match child.name {
                    "draw:frame" => self.frame(child, items),
                    _ => self.shape(child, items),
                }
            }
            return;
        }
        let written = shape.elements().any(|child| {
            matches!(child.name, "text:p" | "text:list") && !child.children.is_empty()
        });
        if written {
            self.boxed(shape, shape, long(shape, "svg:width").unwrap_or(0.));
        }
    }

    /// The blocks right inside an element.
    fn blocks(&mut self, element: &Element, list: Option<&InList>, out: &mut Vec<Block>) {
        for child in element.elements() {
            if self.full || self.stop.load(Ordering::Relaxed) {
                return;
            }
            self.block(child, list, out);
        }
    }

    fn block(&mut self, child: &Element, list: Option<&InList>, out: &mut Vec<Block>) {
        match child.name {
            "text:p" | "text:h" => self.paragraph(child, list, out),
            "text:list" => self.list(child, list, out),
            "table:table" => self.table(child, out),
            "text:section"
            | "text:index-body"
            | "text:table-of-content"
            | "text:alphabetical-index"
            | "text:illustration-index"
            | "text:table-index"
            | "text:object-index"
            | "text:user-index"
            | "text:bibliography"
            | "text:index-title"
            | "text:numbered-paragraph" => self.blocks(child, list, out),
            "draw:frame" | "draw:custom-shape" | "draw:rect" | "draw:ellipse" | "draw:g" => {
                // What is tied to the page and not to a paragraph.
                let mut items = Vec::new();
                if child.name == "draw:frame" {
                    self.frame(child, &mut items);
                } else {
                    self.shape(child, &mut items);
                }
                out.append(&mut self.boxes);
                if !items.is_empty() {
                    out.push(Block::Paragraph(Paragraph {
                        items,
                        ..Paragraph::default()
                    }));
                }
            }
            _ => {}
        }
    }

    fn list(&mut self, element: &Element, outer: Option<&InList>, out: &mut Vec<Block>) {
        let depth = outer.map_or(1, |outer| outer.depth + 1).min(LEVELS);
        let style = element
            .get("text:style-name")
            .map(|name| name.into_owned())
            .or_else(|| outer.and_then(|outer| outer.style.clone()));
        if outer.is_none() {
            // A list counts from its start, or goes on from another.
            let goes_on = element.get("text:continue-numbering").as_deref() == Some("true");
            self.counts = match (element.get("text:continue-list"), &style) {
                (Some(name), _) => self.by_name.get(&*name).copied().unwrap_or_default(),
                (None, Some(style)) if goes_on => {
                    self.by_style.get(style).copied().unwrap_or_default()
                }
                _ => Counts::default(),
            };
        }
        for item in element.elements() {
            let marked = match item.name {
                "text:list-item" => true,
                "text:list-header" => false,
                _ => continue,
            };
            if let Some(start) = item.number::<u64>("text:start-value") {
                self.counts[depth - 1] = start.checked_sub(1);
            }
            let mut within = InList {
                style: style.clone(),
                depth,
                marked,
            };
            for child in item.elements() {
                if self.full || self.stop.load(Ordering::Relaxed) {
                    return;
                }
                self.block(child, Some(&within), out);
                if matches!(child.name, "text:p" | "text:h") {
                    within.marked = false;
                }
            }
        }
        if outer.is_none() {
            if let Some(style) = style {
                self.by_style.insert(style, self.counts);
            }
            if let Some(name) = element.get("xml:id") {
                self.by_name.insert(name.into_owned(), self.counts);
            }
        }
    }

    /// From here on the paper is that of another master page.
    fn turn(&mut self, master: &str, out: &mut Vec<Block>) {
        if self.margin || self.depth > 0 {
            return;
        }
        let section = self.section(master);
        if self.begun {
            self.paper.sections.push(section);
            out.push(Block::Section(self.paper.sections.len() - 1));
        } else {
            self.paper.sections[0] = section;
        }
    }

    fn paragraph(&mut self, element: &Element, list: Option<&InList>, out: &mut Vec<Block>) {
        let name = element.get("text:style-name");
        let style = self.styled(name.as_deref());
        if let Some(master) = &style.master {
            self.turn(master, out);
        }
        let mut all = style.setting.clone();
        let base = style.letters.clone();
        let mut items = Vec::new();

        // The list it is in, or the numbering of the headings.
        let heading = (element.name == "text:h" && list.is_none())
            .then(|| element.number::<usize>("text:outline-level").unwrap_or(1));
        let own = if self.margin {
            &self.book.of_margins
        } else {
            &self.book.of_text
        };
        let found = match (list, heading) {
            (Some(list), _) => list
                .style
                .clone()
                .or_else(|| style.list.clone())
                .and_then(|name| {
                    let key = format!("list/{name}");
                    own.get(&key).or_else(|| self.book.named.get(&key)).copied()
                })
                .map(|found| (found, list.depth, list.marked)),
            (None, Some(depth)) => self
                .book
                .outline
                .map(|outline| (outline, depth.clamp(1, LEVELS), true)),
            _ => None,
        };
        if let Some((found, depth, marked)) = found
            && let Some(level) = self.level(found, depth)
        {
            let (mut left, mut first) = (level.left, level.first);
            if let Some((space, least)) = level.older {
                left = Some(all.left.unwrap_or(0.) + space + least);
                first = Some(-least);
            } else if style.indented || heading.is_some() && left.is_none() {
                left = all.left;
                first = all.first;
            }
            all.left = left.or(all.left);
            all.first = first.or(all.first);
            if marked {
                let mut counts = if heading.is_some() {
                    self.outline
                } else {
                    self.counts
                };
                let label = self.label(found, &level, depth, &mut counts);
                if heading.is_some() {
                    self.outline = counts;
                } else {
                    self.counts = counts;
                }
                if !label.is_empty() {
                    let mut look = base.clone();
                    look.underline = None;
                    look.highlight = None;
                    look.with(&level.letters);
                    // A sign from a font of signs is drawn with letters.
                    if level.bullet.is_some() {
                        look.family = base.family.clone();
                    }
                    let look = look.look();
                    // A sign of the older kind with no width of its own has
                    // no stop to reach.
                    let follow = match level.older {
                        Some((_, least)) if least <= 0. => Some(true),
                        _ => level.follow,
                    };
                    match follow {
                        Some(true) => items.push(Item::Text(format!("{label} "), look)),
                        Some(false) => items.push(Item::Text(label, look)),
                        None => {
                            items.push(Item::Text(label, look.clone()));
                            items.push(Item::Tab(look));
                            if let Some(tab) = level.tab {
                                let at = tab - all.left.unwrap_or(0.);
                                all.tabs.push((at, Some((Stop::Left, None))));
                            }
                        }
                    }
                }
            }
        }

        self.spaced = true;
        self.inline(element, &base, &mut items);
        if style.page_after {
            items.push(Item::Page);
        }
        let left = all.left.unwrap_or(0.);
        // A tab stop is measured from where the paragraph starts.
        let mut tabs: Vec<Tab> = all
            .tabs
            .iter()
            .filter_map(|(at, what)| {
                what.map(|(stop, leader)| Tab {
                    at: left + at,
                    stop,
                    leader,
                })
            })
            .collect();
        tabs.sort_by(|one, other| one.at.total_cmp(&other.at));
        tabs.dedup_by(|one, other| (one.at - other.at).abs() < 0.5);
        let side = |place: usize| all.edges[place].flatten();
        self.blocks += 1;
        self.count(0);
        out.append(&mut self.boxes);
        out.push(Block::Paragraph(Paragraph {
            items,
            align: all.align.unwrap_or_default(),
            left,
            right: all.right.unwrap_or(0.),
            first: all.first.unwrap_or(0.),
            before: all.before.unwrap_or(0.),
            after: all.after.unwrap_or(0.),
            leading: all.leading.unwrap_or(Leading::Times(1.)),
            tabs,
            page_before: all.page_before.unwrap_or(false),
            with_next: all.with_next.unwrap_or(false),
            whole: all.whole.unwrap_or(false),
            widows: all.widows.unwrap_or(false),
            fill: all.fill.flatten(),
            edges: [side(0), side(1), side(2), side(3)],
            tight: all.tight.unwrap_or(false),
            kind: style.kind,
            mark: base.look(),
        }));
        if !self.margin && self.depth == 0 {
            self.begun = true;
        }
    }

    fn table(&mut self, element: &Element, out: &mut Vec<Block>) {
        let (book, margin) = (self.book, self.margin);
        let get = |family: &str, name: Option<std::borrow::Cow<str>>, kind: &str| {
            name.map(|name| book.chain(margin, family, &name))
                .unwrap_or_default()
                .into_iter()
                .filter_map(|style| style.child(kind))
                .collect::<Vec<_>>()
        };
        let about = get(
            "table",
            element.get("table:style-name"),
            "style:table-properties",
        );
        let master = element
            .get("table:style-name")
            .and_then(|name| self.book.style(self.margin, "table", &name))
            .and_then(|style| style.get("style:master-page-name"))
            .filter(|master| !master.is_empty());
        if let Some(master) = master {
            self.turn(&master, out);
        }
        let of_table = |name: &str| about.iter().find_map(|about| about.get(name));
        let mut table = Table::default();
        match of_table("table:align").as_deref() {
            Some("center") => table.align = Align::Centre,
            Some("right") => table.align = Align::Right,
            Some("left") => {
                table.indent = of_table("fo:margin-left")
                    .and_then(|indent| length(&indent))
                    .unwrap_or(0.);
            }
            _ => table.share = 1.,
        }
        let mut rows = Vec::new();
        fn gather<'e, 't>(
            element: &'e Element<'t>,
            head: bool,
            columns: &mut Vec<&'e Element<'t>>,
            rows: &mut Vec<(&'e Element<'t>, bool)>,
        ) {
            for child in element.elements() {
                match child.name {
                    "table:table-column" => columns.push(child),
                    "table:table-columns"
                    | "table:table-header-columns"
                    | "table:table-column-group" => gather(child, head, columns, rows),
                    "table:table-row" => rows.push((child, head)),
                    "table:table-header-rows" => gather(child, true, columns, rows),
                    "table:table-rows" | "table:table-row-group" => {
                        gather(child, head, columns, rows);
                    }
                    _ => {}
                }
            }
        }
        let mut columns = Vec::new();
        gather(element, false, &mut columns, &mut rows);
        let mut relative = false;
        for column in columns {
            let about = get(
                "table-column",
                column.get("table:style-name"),
                "style:table-column-properties",
            );
            let wide = about
                .iter()
                .find_map(|about| long(about, "style:column-width"))
                .or_else(|| {
                    relative = true;
                    about.iter().find_map(|about| {
                        about
                            .get("style:rel-column-width")?
                            .trim_end_matches('*')
                            .parse::<f32>()
                            .ok()
                    })
                })
                .unwrap_or(0.);
            let times = column
                .number::<usize>("table:number-columns-repeated")
                .unwrap_or(1)
                .clamp(1, 64);
            table.columns.extend(std::iter::repeat_n(wide, times));
        }
        if relative || table.columns.iter().any(|column| *column < 1.) {
            // Shares of a width that is not said: of all there is.
            let all: f32 = table.columns.iter().sum();
            let count = table.columns.len().max(1) as f32;
            for column in &mut table.columns {
                *column = if all >= 1. && *column >= 1. {
                    *column / all * 468.
                } else {
                    468. / count
                };
            }
            table.share = 1.;
        }
        // How many more rows the cell of each column goes down, and how
        // many columns it is wide.
        let mut down: Vec<(usize, usize)> = Vec::new();
        let in_text = !self.margin && self.depth == 0;
        let count = rows.len();
        self.depth += 1;
        for (number, (raw, head)) in rows.into_iter().enumerate() {
            if self.full || self.stop.load(Ordering::Relaxed) {
                break;
            }
            self.blocks += 1;
            let about = get(
                "table-row",
                raw.get("table:style-name"),
                "style:table-row-properties",
            );
            let of_row = |name: &str| about.iter().find_map(|about| long(about, name));
            let mut row = Row {
                least: of_row("style:row-height")
                    .or_else(|| of_row("style:min-row-height"))
                    .unwrap_or(0.)
                    .clamp(0., 1440.),
                head,
                whole: about
                    .iter()
                    .find_map(|about| about.get("fo:keep-together"))
                    .is_some_and(|keeps| keeps == "always"),
                ..Row::default()
            };
            let mut column = 0;
            let mut covered = 0;
            for raw_cell in raw.elements() {
                if column >= 64 {
                    break;
                }
                if down.len() <= column {
                    down.resize(column + 1, (0, 1));
                }
                match raw_cell.name {
                    "table:covered-table-cell" => {
                        if covered > 0 {
                            covered -= 1;
                        } else if down[column].0 > 0 {
                            let span = down[column].1.max(1);
                            down[column].0 -= 1;
                            row.cells.push(Cell {
                                span,
                                joined: Joined::GoesOn,
                                insets: [0.; 4],
                                ..Cell::default()
                            });
                            covered = span - 1;
                            column += span;
                        } else {
                            row.cells.push(Cell {
                                insets: [0.; 4],
                                ..Cell::default()
                            });
                            column += 1;
                        }
                    }
                    "table:table-cell" => {
                        let span = raw_cell
                            .number::<usize>("table:number-columns-spanned")
                            .unwrap_or(1)
                            .clamp(1, 64);
                        let rows_down = raw_cell
                            .number::<usize>("table:number-rows-spanned")
                            .unwrap_or(1)
                            .clamp(1, 4096);
                        let mut cell = Cell {
                            span,
                            insets: [0.; 4],
                            joined: if rows_down > 1 {
                                Joined::Starts
                            } else {
                                Joined::No
                            },
                            ..Cell::default()
                        };
                        down[column] = (rows_down - 1, span);
                        covered = span - 1;
                        let about = get(
                            "table-cell",
                            raw_cell.get("table:style-name"),
                            "style:table-cell-properties",
                        );
                        for properties in about.iter().rev() {
                            if let Some(ground) = fill(properties) {
                                cell.fill = ground;
                            }
                            let (edges, rooms) = borders(properties);
                            for place in 0..4 {
                                if let Some(edge) = edges[place] {
                                    cell.edges[place] = edge;
                                }
                                if let Some(room) = rooms[place] {
                                    cell.insets[place] = room.clamp(0., 72.);
                                }
                            }
                            match properties.get("style:vertical-align").as_deref() {
                                Some("middle") => cell.anchor = Anchor::Middle,
                                Some("bottom") => cell.anchor = Anchor::Bottom,
                                Some(_) => cell.anchor = Anchor::Top,
                                None => {}
                            }
                        }
                        self.blocks(raw_cell, None, &mut cell.blocks);
                        row.cells.push(cell);
                        column += span;
                    }
                    _ => {}
                }
            }
            table.rows.push(row);
            // A long table of the text is handed over a stretch at a time,
            // between two rows that share no cell.
            if in_text
                && table.rows.len() >= STRETCH
                && number + 1 < count
                && down.iter().all(|(more, _)| *more == 0)
            {
                same_as_above(&mut table.rows);
                let rows = std::mem::take(&mut table.rows);
                self.paper.blocks.append(out);
                self.paper.blocks.push(Block::Table(Table {
                    rows,
                    ..table.clone()
                }));
                table.goes_on = true;
                self.begun = true;
                self.flush();
            }
        }
        same_as_above(&mut table.rows);
        self.depth -= 1;
        if !table.rows.is_empty() {
            out.push(Block::Table(table));
            if !self.margin && self.depth == 0 {
                self.begun = true;
            }
        }
    }

    /// What a master page has at its head or its foot.
    fn margin(&mut self, master: Found<'t>, name: &str) -> Vec<Block> {
        let Some(part) = master.child(name) else {
            return Vec::new();
        };
        if part.get("style:display").as_deref() == Some("false") {
            return Vec::new();
        }
        let was = std::mem::replace(&mut self.margin, true);
        let (boxes, spaced) = (std::mem::take(&mut self.boxes), self.spaced);
        let mut blocks = Vec::new();
        self.blocks(part, None, &mut blocks);
        self.margin = was;
        self.boxes = boxes;
        self.spaced = spaced;
        blocks
    }

    /// The paper of a master page, and what stands at its head and foot.
    fn section(&mut self, name: &str) -> Section {
        let book = self.book;
        let Some(master) = book
            .named
            .get(&format!("master/{name}"))
            .copied()
            .or(book.first_master)
        else {
            return Section::default();
        };
        let mut section = Section::default();
        let layout = master.get("style:page-layout-name").and_then(|layout| {
            let key = format!("layout/{layout}");
            book.of_margins
                .get(&key)
                .or_else(|| book.named.get(&key))
                .or_else(|| book.of_text.get(&key))
                .copied()
        });
        if let Some(layout) = layout {
            if let Some(about) = layout.child("style:page-layout-properties") {
                if let (Some(wide), Some(tall)) =
                    (long(about, "fo:page-width"), long(about, "fo:page-height"))
                {
                    section.size = (wide, tall);
                }
                let all = long(about, "fo:margin");
                for (place, side) in ["left", "top", "right", "bottom"].iter().enumerate() {
                    if let Some(margin) = long(about, &format!("fo:margin-{side}")).or(all) {
                        section.margins[place] = margin;
                    }
                }
            }
            let gap = |part: &str, side: &str| {
                layout
                    .path(&[part, "style:header-footer-properties"])
                    .and_then(|about| long(about, side))
                    .unwrap_or(0.)
                    .clamp(0., 144.)
            };
            section.head_gap = gap("style:header-style", "fo:margin-bottom");
            section.foot_gap = gap("style:footer-style", "fo:margin-top");
        }
        // The head starts where the margin ends, and the text under it.
        section.head_at = section.margins[1];
        section.foot_at = section.margins[3];
        section.head = self.margin(master, "style:header");
        section.foot = self.margin(master, "style:footer");
        let after = master
            .get("style:next-style-name")
            .filter(|next| !next.is_empty() && *next != name)
            .and_then(|next| book.named.get(&format!("master/{next}")).copied());
        if let Some(after) = after {
            // Its first page is its own, and the rest are of another.
            let head = self.margin(after, "style:header");
            let foot = self.margin(after, "style:footer");
            section.first_head = Some(std::mem::replace(&mut section.head, head));
            section.first_foot = Some(std::mem::replace(&mut section.foot, foot));
        } else if master.child("style:header-first").is_some()
            || master.child("style:footer-first").is_some()
        {
            section.first_head = Some(self.margin(master, "style:header-first"));
            section.first_foot = Some(self.margin(master, "style:footer-first"));
        }
        section.sound()
    }
}

/// Gives a cell that covers rows its lines and its ground on all of them.
fn same_as_above(rows: &mut [Row]) {
    let mut above = HashMap::new();
    for row in rows {
        let mut column = 0;
        for cell in &mut row.cells {
            match cell.joined {
                Joined::Starts => {
                    above.insert(column, (cell.edges, cell.fill));
                }
                Joined::GoesOn => {
                    if let Some((edges, fill)) = above.get(&column) {
                        (cell.edges, cell.fill) = (*edges, *fill);
                    }
                }
                Joined::No => {}
            }
            column += cell.span.max(1);
        }
    }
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
        held = (held << 6 | u32::from(six)) & 0xff_ffff;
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

/// The families the document gives a name to, and the kind of each.
fn fonts(
    decls: &Element,
    names: &mut HashMap<String, Arc<str>>,
    kinds: &mut HashMap<String, Kind>,
) {
    for face in decls
        .elements()
        .flat_map(|decls| decls.all("style:font-face"))
    {
        let Some(name) = face.get("style:name") else {
            continue;
        };
        let family = face
            .get("svg:font-family")
            .map(|family| {
                let first = family.split(',').next().unwrap_or_default();
                first.trim().trim_matches(['\'', '"']).to_string()
            })
            .filter(|family| !family.is_empty())
            .unwrap_or_else(|| name.to_string());
        let fixed = face.get("style:font-pitch").as_deref() == Some("fixed");
        let kind = match face.get("style:font-family-generic").as_deref() {
            Some("modern") if fixed => Kind::Mono,
            Some("roman") => Kind::Serif,
            Some("swiss") => Kind::Sans,
            Some("script") => Kind::Script,
            _ if fixed => Kind::Mono,
            _ => Kind::Unknown,
        };
        kinds.entry(family.to_lowercase()).or_insert(kind);
        names
            .entry(name.into_owned())
            .or_insert_with(|| Arc::from(family.as_str()));
    }
}

/// The parts of a document: the source of each element that holds styles,
/// and that of its text.
#[derive(Default)]
struct Parts<'x> {
    fonts: Vec<&'x str>,
    named: &'x str,
    masters: &'x str,
    of_text: &'x str,
    of_margins: &'x str,
    /// From where the text starts to the end of its file.
    body: &'x str,
    /// How many pages the file says it has.
    said: Option<usize>,
}

impl<'x> Parts<'x> {
    /// Takes the parts of one file. `text` says it is the one with the
    /// text, and `styles` the one with the named styles. The text is taken
    /// from where it starts and not looked through: it is the last part
    /// of its file, and is read as the pages are asked for.
    fn take(&mut self, xml: &'x str, root: &str, text: bool, styles: bool) {
        let (before, body) = match xml.find("<office:body").filter(|_| text) {
            Some(at) => xml.split_at(at),
            None => (xml, ""),
        };
        for (name, source) in each(before, root) {
            match name {
                "office:font-face-decls" => self.fonts.push(source),
                "office:styles" if styles => self.named = source,
                "office:master-styles" if styles => self.masters = source,
                "office:automatic-styles" => {
                    if text {
                        self.of_text = source;
                    }
                    if styles {
                        self.of_margins = source;
                    }
                }
                "office:meta" => self.said = pages_said(source).or(self.said),
                _ => {}
            }
        }
        if text {
            self.body = body;
        }
    }
}

/// How many pages a document says it had when it was last written, from
/// what it says about itself.
fn pages_said(meta: &str) -> Option<usize> {
    const NAME: &str = "meta:page-count=";
    let said = &meta[meta.find(NAME)? + NAME.len()..];
    let quote = said.chars().next()?;
    said[quote.len_utf8()..]
        .split(quote)
        .next()?
        .trim()
        .parse()
        .ok()
        .filter(|pages| *pages > 0)
}

/// Reads a document from its parts: its styles at once, and its text a
/// block at a time, each handed to `sink` as it is read.
fn document(
    parts: &Parts,
    cut: bool,
    stop: &AtomicBool,
    sink: &mut dyn FnMut(&mut Paper) -> bool,
) -> Option<Paper> {
    if !parts.body.contains("<office:text") {
        return None;
    }
    let trees = [parts.named, parts.masters, parts.of_text, parts.of_margins].map(Element::parse);
    let mut book = Book::default();
    book.index(trees[0].elements().next(), 0);
    book.index(trees[1].elements().next(), 0);
    book.index(trees[2].elements().next(), 1);
    book.index(trees[3].elements().next(), 2);
    let mut names = HashMap::new();
    let mut paper = Paper {
        tab: 35.4,
        cut,
        said: parts.said,
        ..Paper::default()
    };
    for source in &parts.fonts {
        fonts(&Element::parse(source), &mut names, &mut paper.kinds);
    }
    if let Some(tab) = book
        .usual
        .get("paragraph")
        .and_then(|usual| usual.child(PARAGRAPH))
        .and_then(|about| long(about, "style:tab-stop-distance"))
        .filter(|tab| *tab >= 1.)
    {
        paper.tab = tab;
    }
    paper.sections.push(Section::default());
    let mut reader = Reader {
        book: &book,
        fonts: &names,
        stop,
        sink,
        paper,
        settled: HashMap::new(),
        margin: false,
        depth: 0,
        begun: false,
        letters: 0,
        blocks: 0,
        full: false,
        spaced: true,
        boxes: Vec::new(),
        ended: Vec::new(),
        counts: Counts::default(),
        by_style: HashMap::new(),
        by_name: HashMap::new(),
        outline: Counts::default(),
        kept: 0,
    };
    reader.paper.sections[0] = reader.section("Standard");
    let mut blocks = Vec::new();
    for (_, source) in each(parts.body, "office:text") {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        if reader.full {
            reader.paper.cut = true;
            break;
        }
        let tree = Element::parse(source);
        reader.blocks(&tree, None, &mut blocks);
        // What stands before the first paragraph waits for it: that one
        // can still say what paper the text begins on.
        if reader.begun {
            reader.paper.blocks.append(&mut blocks);
            reader.flush();
        }
    }
    if stop.load(Ordering::Relaxed) {
        return None;
    }
    reader.paper.blocks.append(&mut blocks);
    for note in std::mem::take(&mut reader.ended) {
        reader.paper.blocks.extend(note);
    }
    Some(reader.paper)
}

/// A file that is one XML document, with its styles and its text.
fn flat(
    xml: &str,
    cut: bool,
    stop: &AtomicBool,
    sink: &mut dyn FnMut(&mut Paper) -> bool,
) -> Option<Paper> {
    let mut parts = Parts::default();
    parts.take(xml, "office:document", true, true);
    document(&parts, cut, stop, sink)
}

/// What is read of a zip: the part with the text, whether it was cut, the
/// part with the styles, and the one that says how many pages there were.
struct Zipped {
    content: String,
    cut: bool,
    styles: String,
    meta: String,
}

fn zipped<R: Read + Seek>(package: &mut Package<R>) -> Result<Option<Zipped>, Locked> {
    // A file with a password says how each part is locked, or is one
    // locked part.
    let locked = package.has("encrypted-package")
        || package
            .text("META-INF/manifest.xml")
            .is_some_and(|(manifest, _)| manifest.contains("encryption-data"));
    if locked {
        return Err(Locked);
    }
    let Some((content, cut)) = package.text("content.xml") else {
        return Ok(None);
    };
    let mut part = |name: &str| package.text(name).map(|(xml, _)| xml).unwrap_or_default();
    Ok(Some(Zipped {
        content,
        cut,
        styles: part("styles.xml"),
        meta: part("meta.xml"),
    }))
}

impl Zipped {
    fn document(
        &self,
        stop: &AtomicBool,
        sink: &mut dyn FnMut(&mut Paper) -> bool,
    ) -> Option<Paper> {
        let mut parts = Parts::default();
        parts.take(&self.styles, "office:document-styles", false, true);
        parts.take(&self.content, "office:document-content", true, false);
        parts.said = pages_said(&self.meta);
        document(&parts, self.cut, stop, sink)
    }
}

/// Reads an OpenDocument text as paper, a block at a time: `sink` is given
/// the paper each time it has gained a block or a stretch of a table,
/// takes those from it, and says whether to go on. What comes back is the
/// paper with what `sink` was not given. `None` when the file is not one
/// or the reading is stopped.
pub fn open(
    path: &Path,
    stop: &AtomicBool,
    sink: &mut dyn FnMut(&mut Paper) -> bool,
) -> Result<Option<Paper>, Locked> {
    let is_flat = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("fodt"));
    let Ok(file) = File::open(path) else {
        return Ok(None);
    };
    let file = BufReader::new(file);
    if !is_flat {
        // The file is let go before its text is read, which can take as
        // long as the document is on show.
        let Some(read) = Package::open(file).map(|mut zip| zipped(&mut zip)) else {
            return Ok(None);
        };
        return Ok(read?.and_then(|zipped| zipped.document(stop, sink)));
    }
    let mut bytes = Vec::new();
    if file.take(MOST_XML).read_to_end(&mut bytes).is_err() {
        return Ok(None);
    }
    let cut = bytes.len() as u64 == MOST_XML;
    Ok(flat(&text_of(&bytes), cut, stop, sink))
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use super::*;
    use crate::paper::Look;

    fn flat_paper(styles: &str, automatic: &str, masters: &str, text: &str) -> Paper {
        let xml = format!(
            "<office:document><office:font-face-decls>\
             <style:font-face style:name=\"Liberation Serif\" svg:font-family=\"&apos;Liberation Serif&apos;\" style:font-family-generic=\"roman\"/>\
             <style:font-face style:name=\"Mono\" svg:font-family=\"Fira Code\" style:font-pitch=\"fixed\"/>\
             </office:font-face-decls>\
             <office:styles>{styles}</office:styles>\
             <office:automatic-styles>{automatic}</office:automatic-styles>\
             <office:master-styles>{masters}</office:master-styles>\
             <office:body><office:text>{text}</office:text></office:body></office:document>"
        );
        flat(&xml, false, &AtomicBool::new(false), &mut |_| true).unwrap()
    }

    fn package<R: Read + Seek>(
        package: &mut Package<R>,
        stop: &AtomicBool,
    ) -> Result<Option<Paper>, Locked> {
        Ok(zipped(package)?.and_then(|zipped| zipped.document(stop, &mut |_| true)))
    }

    fn paragraphs(blocks: &[Block]) -> Vec<&Paragraph> {
        blocks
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

    const STYLES: &str = r##"
        <style:default-style style:family="paragraph">
          <style:paragraph-properties style:tab-stop-distance="1.25cm" fo:orphans="2" fo:widows="2"/>
          <style:text-properties style:font-name="Liberation Serif" fo:font-size="12pt"/></style:default-style>
        <style:style style:name="Standard" style:family="paragraph"/>
        <style:style style:name="Text_20_body" style:family="paragraph" style:parent-style-name="Standard">
          <style:paragraph-properties fo:margin-top="0cm" fo:margin-bottom="0.247cm" fo:line-height="115%"/></style:style>
        <style:style style:name="Heading" style:family="paragraph" style:parent-style-name="Text_20_body">
          <style:paragraph-properties fo:keep-with-next="always" fo:margin-top="12pt" fo:text-align="center">
            <style:tab-stops><style:tab-stop style:position="2in" style:type="right" style:leader-style="dotted" style:leader-text="."/></style:tab-stops>
          </style:paragraph-properties>
          <style:text-properties style:font-name="Mono" fo:font-size="150%" fo:font-weight="bold" fo:color="#2a6099"/></style:style>
        <style:style style:name="Emphasis" style:family="text"><style:text-properties fo:font-style="italic"/></style:style>"##;

    #[test]
    fn a_stretch_looks_as_its_styles_say_each_over_its_parent() {
        let paper = flat_paper(
            STYLES,
            r##"<style:style style:name="P1" style:family="paragraph" style:parent-style-name="Heading">
                 <style:paragraph-properties fo:margin-left="1in" fo:text-indent="-0.5in" fo:break-before="page"
                   fo:background-color="#ffff00" fo:border-bottom="1.5pt solid #ff0000" fo:padding="2pt"/></style:style>
               <style:style style:name="T1" style:family="text" style:parent-style-name="Emphasis">
                 <style:text-properties style:text-underline-style="solid" fo:font-weight="normal"
                   style:text-position="super 58%" fo:font-variant="small-caps" fo:background-color="#00ff00"/></style:style>
               <style:style style:name="T2" style:family="text"><style:text-properties text:display="none"/></style:style>"##,
            "",
            r#"<text:p text:style-name="Text_20_body">  plain
                 text<text:s text:c="2"/>spaced </text:p>
               <text:h text:style-name="P1" text:outline-level="1">Head <text:span text:style-name="T1">up</text:span><text:span
                 text:style-name="T2">gone</text:span><text:tab/><text:line-break/>end</text:h>"#,
        );
        let found = paragraphs(&paper.blocks);
        let plain = found[0];
        assert_eq!(texts(plain)[0].0, "plain text  spaced ");
        let look = texts(plain)[0].1;
        assert_eq!(
            (&*look.family, look.size, look.bold),
            ("Liberation Serif", 12., false)
        );
        assert_eq!(plain.leading, Leading::Times(1.15));
        assert!((plain.after - 7.).abs() < 0.01 && plain.widows && !plain.with_next);
        assert!((paper.tab - 35.43).abs() < 0.01);
        assert_eq!(paper.kinds["liberation serif"], Kind::Serif);
        assert_eq!(paper.kinds["fira code"], Kind::Mono);

        let head = found[1];
        assert_eq!((head.left, head.first, head.before), (72., -36., 12.));
        assert!(head.with_next && head.page_before && head.align == Align::Centre);
        assert_eq!(head.fill, Some(0xFFFF_00FF));
        assert_eq!(
            head.edges[3],
            Some(Edge {
                colour: 0xFF00_00FF,
                width: 1.5,
                space: 2.
            })
        );
        // A tab stop is measured from where the paragraph starts.
        assert_eq!(
            head.tabs,
            vec![Tab {
                at: 216.,
                stop: Stop::Right,
                leader: Some('.')
            }]
        );
        let runs = texts(head);
        assert_eq!(
            runs.iter().map(|run| run.0).collect::<Vec<_>>(),
            ["Head ", "up", "end"]
        );
        let look = runs[0].1;
        assert_eq!(
            (&*look.family, look.size, look.bold),
            ("Fira Code", 18., true)
        );
        assert_eq!(look.colour, 0x2A60_99FF);
        let look = runs[1].1;
        assert!(look.italic && look.underline && !look.bold);
        assert_eq!((look.raise, look.caps), (Raise::Above, Caps::Small));
        assert_eq!(look.highlight, Some(0x00FF_00FF));
        assert!(matches!(head.items[2], Item::Tab(_)) && head.items[3] == Item::Line);
    }

    const LISTS: &str = r##"
        <text:list-style style:name="Numbered">
          <text:list-level-style-number text:level="1" style:num-suffix="." style:num-format="1">
            <style:list-level-properties text:list-level-position-and-space-mode="label-alignment">
              <style:list-level-label-alignment text:label-followed-by="listtab" text:list-tab-stop-position="0.5in"
                fo:text-indent="-0.25in" fo:margin-left="0.5in"/></style:list-level-properties></text:list-level-style-number>
          <text:list-level-style-number text:level="2" style:num-prefix="(" style:num-suffix=")" style:num-format="a"
            text:display-levels="2" text:start-value="3">
            <style:list-level-properties text:space-before="0.5in" text:min-label-width="0.25in"/></text:list-level-style-number>
        </text:list-style>
        <text:list-style style:name="Dots">
          <text:list-level-style-bullet text:level="1" text:bullet-char="&#x2022;">
            <style:list-level-properties text:list-level-position-and-space-mode="label-alignment">
              <style:list-level-label-alignment text:label-followed-by="space" fo:text-indent="-18pt" fo:margin-left="36pt"/>
            </style:list-level-properties>
            <style:text-properties fo:font-family="OpenSymbol" fo:color="#ff0000"/></text:list-level-style-bullet>
        </text:list-style>
        <text:outline-style style:name="Outline">
          <text:outline-level-style text:level="1" style:num-format="1"/>
          <text:outline-level-style text:level="2" style:num-format="1" text:display-levels="2"/>
          <text:outline-level-style text:level="3" style:num-format=""/></text:outline-style>"##;

    #[test]
    fn lists_and_headings_count_as_their_levels_say() {
        let item = |text: &str| format!("<text:list-item><text:p>{text}</text:p></text:list-item>");
        let text = format!(
            r#"<text:h text:outline-level="1">Chapter</text:h>
               <text:list text:style-name="Numbered" xml:id="first">{}<text:list-item><text:p>two</text:p><text:p>more</text:p>
                 <text:list>{}{}</text:list></text:list-item>{}</text:list>
               <text:h text:outline-level="2">Part</text:h><text:h text:outline-level="3">Bare</text:h>
               <text:list text:style-name="Dots">{}</text:list>
               <text:list text:style-name="Numbered" text:continue-numbering="true">{}</text:list>
               <text:list text:style-name="Numbered"><text:list-item text:start-value="7"><text:p>seven</text:p></text:list-item></text:list>
               <text:h text:outline-level="1">Next</text:h>"#,
            item("one"),
            item("deep"),
            item("deeper"),
            item("three"),
            item("dot"),
            item("four"),
        );
        let paper = flat_paper(LISTS, "", "", &text);
        let found = paragraphs(&paper.blocks);
        let labels: Vec<&str> = found.iter().map(|one| texts(one)[0].0).collect();
        assert_eq!(
            labels,
            [
                "1",
                "1.",
                "2.",
                "more",
                "(2.c)",
                "(2.d)",
                "3.",
                "1.1",
                "Bare",
                "\u{2022} ",
                "4.",
                "7.",
                "2"
            ]
        );
        // The sign is followed by a tab, and the lines hang from it.
        assert!(matches!(found[1].items[1], Item::Tab(_)));
        assert_eq!((found[1].left, found[1].first), (36., -18.));
        assert_eq!((found[3].left, found[3].first), (36., -18.));
        // The older kind of level says how wide its sign is.
        assert_eq!((found[4].left, found[4].first), (54., -18.));
        let dot = texts(found[9])[0].1;
        assert_eq!((dot.colour, &*dot.family), (0xFF00_00FF, "Times New Roman"));
    }

    #[test]
    fn the_paper_is_that_of_the_master_page_a_style_names() {
        let masters = r#"<style:master-page style:name="Standard" style:page-layout-name="Mpm1">
              <style:header><text:p>Head <text:page-number text:select-page="current">1</text:page-number> of <text:page-count>9</text:page-count></text:p></style:header>
            </style:master-page>
            <style:master-page style:name="Wide" style:page-layout-name="Mpm2"/>"#;
        let automatic = r#"<style:page-layout style:name="Mpm1">
              <style:page-layout-properties fo:page-width="21.001cm" fo:page-height="29.7cm" fo:margin-top="2cm"
                fo:margin-bottom="2cm" fo:margin-left="2.5cm" fo:margin-right="1.5cm"/>
              <style:header-style><style:header-footer-properties fo:min-height="0cm" fo:margin-bottom="0.5cm"/></style:header-style>
            </style:page-layout>
            <style:page-layout style:name="Mpm2">
              <style:page-layout-properties fo:page-width="11in" fo:page-height="8.5in" fo:margin="1in"/></style:page-layout>
            <style:style style:name="P9" style:family="paragraph" style:master-page-name="Wide"/>"#;
        let paper = flat_paper(
            "",
            automatic,
            masters,
            r#"<text:p>one <text:page-number>3</text:page-number></text:p><text:p text:style-name="P9">two</text:p>"#,
        );
        assert_eq!(paper.sections.len(), 2);
        let first = &paper.sections[0];
        assert!((first.size.0 - 595.3).abs() < 0.1 && (first.size.1 - 841.9).abs() < 0.1);
        assert!((first.margins[0] - 70.87).abs() < 0.01 && (first.margins[2] - 42.52).abs() < 0.01);
        assert!((first.head_at - 56.69).abs() < 0.01 && (first.head_gap - 14.17).abs() < 0.01);
        let head = paragraphs(&first.head)[0];
        assert!(matches!(head.items[1], Item::PageNumber(_)));
        assert!(matches!(head.items[3], Item::PageCount(_)));
        assert_eq!(paper.sections[1].size, (792., 612.));
        assert_eq!(paper.sections[1].margins, [72.; 4]);
        // In the text the number of a page is the one the file has.
        assert_eq!(texts(paragraphs(&paper.blocks)[0])[0].0, "one 3");
        assert_eq!(paper.blocks[1], Block::Section(1));
    }

    #[test]
    fn tables_notes_and_frames_are_read_where_they_belong() {
        let automatic = r##"
            <style:style style:name="T" style:family="table"><style:table-properties style:width="6in" table:align="center"/></style:style>
            <style:style style:name="T.A" style:family="table-column"><style:table-column-properties style:column-width="2in"/></style:style>
            <style:style style:name="T.B" style:family="table-column"><style:table-column-properties style:column-width="4in"/></style:style>
            <style:style style:name="T.1" style:family="table-row"><style:table-row-properties style:min-row-height="0.5in" fo:keep-together="always"/></style:style>
            <style:style style:name="T.A1" style:family="table-cell"><style:table-cell-properties fo:background-color="#cccccc"
              fo:padding="0.05in" fo:border="0.5pt solid #000000" fo:border-right="none" style:vertical-align="middle"/></style:style>
            <style:style style:name="fr1" style:family="graphic"><style:graphic-properties style:wrap="none"
              style:horizontal-pos="center" fo:background-color="#eeeeee" fo:border="1pt solid #0000ff" fo:padding="4pt"/></style:style>"##;
        let text = r#"<table:table table:style-name="T">
              <table:table-column table:style-name="T.A"/><table:table-column table:style-name="T.B" table:number-columns-repeated="2"/>
              <table:table-header-rows><table:table-row table:style-name="T.1">
                <table:table-cell table:style-name="T.A1" table:number-columns-spanned="2"><text:p>wide</text:p></table:table-cell>
                <table:covered-table-cell/><table:table-cell table:number-rows-spanned="2"><text:p>tall</text:p></table:table-cell>
              </table:table-row></table:table-header-rows>
              <table:table-row><table:table-cell><text:p>a</text:p></table:table-cell><table:table-cell><text:p>b</text:p></table:table-cell>
                <table:covered-table-cell/></table:table-row></table:table>
            <text:p>Said<text:note text:note-class="footnote"><text:note-citation>1</text:note-citation>
              <text:note-body><text:p>below</text:p></text:note-body></text:note> and <draw:frame draw:style-name="fr1"
                text:anchor-type="paragraph" svg:width="3in" svg:height="1in"><draw:text-box><text:p>boxed</text:p></draw:text-box></draw:frame><draw:frame
                text:anchor-type="as-char" svg:width="2in" svg:height="1in"><draw:image xlink:href="Pictures/one.png"/></draw:frame><draw:frame
                svg:width="1in" svg:height="1in"><draw:image><office:binary-data>iVBORw0KGgo=</office:binary-data></draw:image></draw:frame></text:p>"#;
        let paper = flat_paper("", automatic, "", text);
        let Block::Table(table) = &paper.blocks[0] else {
            panic!("no table");
        };
        assert_eq!(table.columns, [144., 288., 288.]);
        assert_eq!((table.align, table.share), (Align::Centre, 0.));
        let (head, under) = (&table.rows[0], &table.rows[1]);
        assert!(head.head && head.whole && head.least == 36. && !under.head);
        let wide = &head.cells[0];
        assert_eq!(
            (wide.span, wide.fill, wide.anchor),
            (2, Some(0xCCCC_CCFF), Anchor::Middle)
        );
        assert!(wide.insets.iter().all(|inset| (inset - 3.6).abs() < 0.01));
        assert!(wide.edges[0].is_some() && wide.edges[2].is_none());
        assert_eq!(head.cells.len(), 2);
        assert_eq!(head.cells[1].joined, Joined::Starts);
        assert_eq!(under.cells.len(), 3);
        assert_eq!(under.cells[2].joined, Joined::GoesOn);
        // The box of text stands before its paragraph.
        let Block::Table(boxed) = &paper.blocks[1] else {
            panic!("no box");
        };
        assert_eq!(
            (boxed.columns.as_slice(), boxed.align),
            (&[216.][..], Align::Centre)
        );
        let cell = &boxed.rows[0].cells[0];
        assert_eq!((cell.fill, cell.insets), (Some(0xEEEE_EEFF), [4.; 4]));
        let Block::Paragraph(said) = &paper.blocks[2] else {
            panic!("no paragraph");
        };
        let words: String = texts(said).iter().map(|(text, _)| *text).collect();
        assert_eq!(words, "Said1 and ");
        assert_eq!(texts(said)[1].1.raise, Raise::Above);
        assert!(said.items.contains(&Item::Note(0)));
        let note = paragraphs(&paper.notes[0])[0];
        assert_eq!(texts(note)[0].0, "1");
        assert!(matches!(note.items[1], Item::Tab(_)));
        let pictures: Vec<_> = said
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Picture(picture) => Some((picture.wide, picture.place)),
                _ => None,
            })
            .collect();
        assert_eq!(
            pictures,
            [(144., Place::Inline), (72., Place::Apart(Across::Left))]
        );
        assert_eq!(
            paper.pictures[0].kept,
            Kept::Part("Pictures/one.png".into())
        );
        assert!(
            matches!(&paper.pictures[1].kept, Kept::Bytes(bytes) if bytes.starts_with(b"\x89PNG"))
        );
    }

    #[test]
    fn a_locked_file_says_so_and_a_zip_is_read_from_its_two_parts() {
        let zip = |parts: &[(&str, &str)]| {
            let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
            for (name, text) in parts {
                zip.start_file(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(text.as_bytes()).unwrap();
            }
            Package::open(Cursor::new(zip.finish().unwrap().into_inner())).unwrap()
        };
        let stop = AtomicBool::new(false);
        let locked = zip(&[(
            "META-INF/manifest.xml",
            "<manifest:file-entry><manifest:encryption-data/></manifest:file-entry>",
        )]);
        assert!(package(&mut { locked }, &stop).is_err());
        let mut read = zip(&[
            (
                "styles.xml",
                r#"<office:document-styles><office:styles>
                   <style:style style:name="Big" style:family="paragraph"><style:text-properties fo:font-size="20pt"/></style:style>
                   </office:styles></office:document-styles>"#,
            ),
            (
                "content.xml",
                r#"<office:document-content><office:automatic-styles>
                   <style:style style:name="P1" style:family="paragraph" style:parent-style-name="Big">
                     <style:text-properties fo:font-weight="bold"/></style:style></office:automatic-styles>
                   <office:body><office:text><text:p text:style-name="P1">Hello</text:p></office:text></office:body>
                   </office:document-content>"#,
            ),
        ]);
        let paper = package(&mut read, &stop).unwrap().unwrap();
        let look = texts(paragraphs(&paper.blocks)[0])[0].1.clone();
        assert!(look.bold && look.size == 20.);
        assert!(
            package(&mut zip(&[("other", "x")]), &stop)
                .unwrap()
                .is_none()
        );
    }
}
