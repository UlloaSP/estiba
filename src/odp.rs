//! An OpenDocument presentation (odp, otp) as slides. Without GPUI.
//!
//! Its pages are in `content.xml`, each a list of frames with a place and a
//! size. How a frame, a paragraph or a stretch of text looks is in the style
//! it names: an automatic one beside the pages, or a named one in
//! `styles.xml`, each after the one it gives as its parent. The master page
//! of a page is in `styles.xml` too, with what stands behind every page made
//! from it.
//!
//! Left out: charts and other embedded objects without a picture of
//! themselves, shapes that are neither a box nor an ellipse nor a straight
//! line, turned shapes, effects, animations and notes.

use std::{
    borrow::Cow,
    collections::HashMap,
    fs::File,
    io::{BufReader, Seek},
    path::Path,
};

use crate::{
    docx::{Inner, each},
    markdown::{in_letters, in_roman},
    markup::decoded,
    ooxml::Package,
    slides::{
        Align, Anchor, BLACK, Bullet, Cell, Deck, Element, Fill, Frame, Inside, MOST_PARAGRAPHS,
        MOST_SHAPES, MOST_SLIDES, MOST_TABLE_COLUMNS, MOST_TABLE_ROWS, Node, Paragraph, Reader,
        Round, Row, Run, Shape, Slide, Table, Text, WHITE, bullet_sign, family_here,
    },
};

/// A length as a style writes it, in points: "2.5cm", "0.4in", "18pt".
pub(crate) fn length(text: &str) -> Option<f32> {
    let text = text.trim();
    let split = text.find(|letter: char| letter.is_ascii_alphabetic() || letter == '%')?;
    let value: f32 = text[..split].trim().parse().ok()?;
    let points = match &text[split..] {
        "cm" => value * 72. / 2.54,
        "mm" => value * 72. / 25.4,
        "in" | "inch" => value * 72.,
        "pt" => value,
        "pc" => value * 12.,
        "px" => value * 0.75,
        _ => return None,
    };
    points.is_finite().then_some(points)
}

/// "45%" as 0.45.
pub(crate) fn share(text: &str) -> Option<f32> {
    let value: f32 = text.trim().strip_suffix('%')?.trim().parse().ok()?;
    value.is_finite().then_some(value / 100.)
}

/// "#3465a4" as `0x3465A4FF`.
pub(crate) fn colour(text: &str) -> Option<u32> {
    let digits = text.trim().strip_prefix('#')?;
    (digits.len() == 6)
        .then(|| u32::from_str_radix(digits, 16).ok())
        .flatten()
        .map(|colour| colour << 8 | 0xff)
}

/// Whether a colour is dark enough for text on it to be white.
fn dark(colour: u32) -> bool {
    let part = |by: u32| ((colour >> by) & 0xff) as f32;
    0.299 * part(24) + 0.587 * part(16) + 0.114 * part(8) < 128.
}

type Found<'t> = &'t Element<'t>;

/// Where a style is named from: a page, or a master page. Each has
/// automatic styles of its own, and the names of one say nothing in the
/// other.
#[derive(Clone, Copy, PartialEq)]
enum Scope {
    Pages,
    Masters,
}

/// Every style of a presentation, by its family and its name.
#[derive(Default)]
struct Book<'t> {
    named: HashMap<String, Found<'t>>,
    of_pages: HashMap<String, Found<'t>>,
    of_masters: HashMap<String, Found<'t>>,
    /// What a family is like where no style says.
    usual: HashMap<String, Found<'t>>,
}

fn index<'t>(
    styles: &mut HashMap<String, Found<'t>>,
    mut usual: Option<&mut HashMap<String, Found<'t>>>,
    from: Option<Found<'t>>,
) {
    for element in from.into_iter().flat_map(Element::elements) {
        let named = |attribute: &str| element.get(attribute);
        let key = match element.name {
            "style:style" => named("style:family")
                .zip(named("style:name"))
                .map(|(family, name)| format!("{family}/{name}")),
            "text:list-style" => named("style:name").map(|name| format!("list/{name}")),
            "draw:fill-image" => named("draw:name").map(|name| format!("image/{name}")),
            "draw:gradient" => named("draw:name").map(|name| format!("gradient/{name}")),
            "style:page-layout" => named("style:name").map(|name| format!("layout/{name}")),
            "style:master-page" => named("style:name").map(|name| format!("master/{name}")),
            "table:table-template" => named("table:name")
                .or_else(|| named("text:style-name"))
                .map(|name| format!("template/{name}")),
            "style:default-style" => {
                if let (Some(usual), Some(family)) = (usual.as_deref_mut(), named("style:family")) {
                    usual.insert(family.into_owned(), element);
                }
                None
            }
            _ => None,
        };
        if let Some(key) = key {
            styles.entry(key).or_insert(element);
        }
    }
}

impl<'t> Book<'t> {
    fn new(content: Found<'t>, styles: Found<'t>) -> Self {
        let mut book = Book::default();
        let styles = styles.child("office:document-styles");
        let part = |name: &str| styles.and_then(|styles| styles.child(name));
        index(
            &mut book.named,
            Some(&mut book.usual),
            part("office:styles"),
        );
        index(&mut book.named, None, part("office:master-styles"));
        index(&mut book.of_masters, None, part("office:automatic-styles"));
        index(
            &mut book.of_pages,
            None,
            content.path(&["office:document-content", "office:automatic-styles"]),
        );
        book
    }

    fn style(&self, scope: Scope, family: &str, name: &str) -> Option<Found<'t>> {
        let key = format!("{family}/{name}");
        let own = match scope {
            Scope::Pages => &self.of_pages,
            Scope::Masters => &self.of_masters,
        };
        own.get(&key).or_else(|| self.named.get(&key)).copied()
    }

    /// A style, then the one it is made from, and so on up to what a shape
    /// is like where nothing says.
    fn chain(&self, scope: Scope, family: &str, name: Option<Cow<str>>) -> Vec<Found<'t>> {
        let mut chain = Vec::new();
        let mut next = name.and_then(|name| self.style(scope, family, &name));
        while let Some(style) = next {
            chain.push(style);
            if chain.len() >= 16 {
                break;
            }
            next = style
                .get("style:parent-style-name")
                .and_then(|parent| self.named.get(&format!("{family}/{parent}")).copied());
        }
        // A paragraph and a span are inside something that has the last
        // word on what they leave unsaid.
        if !matches!(family, "paragraph" | "text") {
            chain.extend(self.usual.get(family));
            if family != "graphic" {
                chain.extend(self.usual.get("graphic"));
            }
        }
        chain
    }
}

/// What the nearest style of a chain that says it says of one property.
fn said<'t>(chain: &[Found<'t>], kind: &str, name: &str) -> Option<Cow<'t, str>> {
    chain.iter().find_map(|style| style.child(kind)?.get(name))
}

const GRAPHIC: &str = "style:graphic-properties";
const PARAGRAPH: &str = "style:paragraph-properties";
const LETTERS: &str = "style:text-properties";

/// The chains a stretch of text is styled by, the nearest last: that of its
/// frame, of its paragraph, of each span it is in.
struct Cascade<'t>(Vec<Vec<Found<'t>>>);

impl<'t> Cascade<'t> {
    fn styles(&self) -> impl Iterator<Item = Found<'t>> + '_ {
        self.0.iter().rev().flatten().copied()
    }

    fn get(&self, kind: &str, name: &str) -> Option<Cow<'t, str>> {
        self.styles().find_map(|style| style.child(kind)?.get(name))
    }

    fn size(&self) -> f32 {
        self.styles()
            .find_map(|style| length(&style.child(LETTERS)?.get("fo:font-size")?))
            .unwrap_or(18.)
            .clamp(1., 4000.)
    }

    /// The colour of the text. One that is left to the program is light on
    /// a dark ground and dark on a light one.
    fn colour(&self, on_dark: bool) -> u32 {
        let said = self.styles().find_map(|style| {
            let letters = style.child(LETTERS)?;
            if letters.get("style:use-window-font-color").as_deref() == Some("true") {
                return Some(None);
            }
            Some(Some(colour(&letters.get("fo:color")?)?))
        });
        match said.flatten() {
            Some(colour) => colour,
            None if on_dark => WHITE,
            None => BLACK,
        }
    }

    fn run(&self, text: String, on_dark: bool) -> Run {
        let letters = |name: &str| self.get(LETTERS, name);
        let lined = |name: &str| letters(name).is_some_and(|line| line != "none");
        let capitals = letters("fo:text-transform").as_deref() == Some("uppercase");
        Run {
            text: if capitals { text.to_uppercase() } else { text },
            size: self.size(),
            bold: letters("fo:font-weight").is_some_and(|weight| {
                weight == "bold" || weight.parse::<u32>().is_ok_and(|weight| weight >= 600)
            }),
            italic: letters("fo:font-style")
                .is_some_and(|style| matches!(&*style, "italic" | "oblique")),
            underline: lined("style:text-underline-style"),
            struck: lined("style:text-line-through-style"),
            colour: self.colour(on_dark),
            family: letters("fo:font-family")
                .or_else(|| letters("style:font-name"))
                .and_then(|family| {
                    family_here(family.trim_end_matches(|last: char| last.is_ascii_digit()))
                }),
        }
    }
}

/// A list a paragraph is in: its style, and how deep the paragraph is.
#[derive(Clone)]
struct InList<'t> {
    style: Option<Found<'t>>,
    depth: usize,
    /// The first paragraph of an item has the bullet.
    marked: bool,
}

struct Scene<'s, 't> {
    book: &'s Book<'t>,
    scope: Scope,
    /// The number of the slide, from one.
    number: usize,
    width: f32,
    /// The ground of the slide is dark.
    on_dark: bool,
}

impl<'t> Scene<'_, 't> {
    fn fill(&self, chain: &[Found<'t>], kind: &str, wide: f32, deck: &mut Deck) -> Fill {
        let get = |name: &str| said(chain, kind, name);
        let named = |family: &str, name: &str| {
            get(name).and_then(|name| self.book.named.get(&format!("{family}/{name}")).copied())
        };
        match get("draw:fill").as_deref() {
            Some("solid") => {
                let Some(solid) = get("draw:fill-color").and_then(|said| colour(&said)) else {
                    return Fill::None;
                };
                let opacity = get("draw:opacity")
                    .and_then(|opacity| share(&opacity))
                    .unwrap_or(1.)
                    .clamp(0., 1.);
                Fill::Solid(solid & !0xff | (opacity * 255.).round() as u32)
            }
            Some("bitmap") => named("image", "draw:fill-image-name")
                .and_then(|image| part_of(&image.get("xlink:href")?))
                .map_or(Fill::None, |part| {
                    Fill::Picture(deck.picture(&part, [0.; 4], wide / self.width.max(1.)))
                }),
            Some("gradient") => named("gradient", "draw:fill-gradient-name")
                .and_then(|blend| {
                    let stop = |name: &str| colour(&blend.get(name)?);
                    // Their angles turn the other way, in tenths of a degree
                    // unless they say degrees, from a blend that runs down
                    // the slide.
                    let turned = blend
                        .get("draw:angle")
                        .and_then(|angle| match angle.strip_suffix("deg") {
                            Some(degrees) => degrees.trim().parse::<f32>().ok(),
                            None => Some(angle.trim().parse::<f32>().ok()? / 10.),
                        })
                        .filter(|turned| turned.is_finite())
                        .unwrap_or(0.);
                    Some(Fill::Blend(
                        stop("draw:start-color")?,
                        stop("draw:end-color")?,
                        (90. - turned).rem_euclid(360.),
                    ))
                })
                .unwrap_or(Fill::None),
            _ => Fill::None,
        }
    }

    fn line(&self, chain: &[Found<'t>]) -> Option<(u32, f32)> {
        let get = |name: &str| said(chain, GRAPHIC, name);
        if !matches!(get("draw:stroke").as_deref(), Some("solid" | "dash")) {
            return None;
        }
        Some((
            get("svg:stroke-color")
                .and_then(|said| colour(&said))
                .unwrap_or(BLACK),
            get("svg:stroke-width")
                .and_then(|width| length(&width))
                .unwrap_or(0.)
                .clamp(0.75, 200.),
        ))
    }

    /// The runs of a paragraph or of a span in it.
    fn inline(
        &self,
        element: Found<'t>,
        cascade: &mut Cascade<'t>,
        runs: &mut Vec<Run>,
        on_dark: bool,
        depth: usize,
    ) {
        for node in &element.children {
            match node {
                Node::Text(text, encoded) => {
                    let text = if *encoded {
                        decoded(text)
                    } else {
                        Cow::Borrowed(*text)
                    };
                    // White space of any kind and length is one space.
                    let mut tidy = String::with_capacity(text.len());
                    let mut spaced = runs
                        .last()
                        .is_none_or(|run| run.text.ends_with([' ', '\n']));
                    for letter in text.chars() {
                        if matches!(letter, ' ' | '\n' | '\r' | '\t') {
                            if !spaced {
                                tidy.push(' ');
                            }
                            spaced = true;
                        } else {
                            tidy.push(letter);
                            spaced = false;
                        }
                    }
                    if !tidy.is_empty() {
                        runs.push(cascade.run(tidy, on_dark));
                    }
                }
                Node::Element(inner) => match inner.name {
                    "text:line-break" => runs.push(cascade.run("\n".into(), on_dark)),
                    "text:s" => {
                        let count = inner.number::<usize>("text:c").unwrap_or(1).clamp(1, 64);
                        runs.push(cascade.run(" ".repeat(count), on_dark));
                    }
                    "text:tab" => runs.push(cascade.run("    ".into(), on_dark)),
                    "text:page-number" => {
                        runs.push(cascade.run(self.number.to_string(), on_dark));
                    }
                    "office:annotation" | "text:note" | "draw:frame" => {}
                    _ if depth < 12 => {
                        let styled = inner.name == "text:span";
                        if styled {
                            cascade.0.push(self.book.chain(
                                self.scope,
                                "text",
                                inner.get("text:style-name"),
                            ));
                        }
                        self.inline(inner, cascade, runs, on_dark, depth + 1);
                        if styled {
                            cascade.0.pop();
                        }
                    }
                    _ => {}
                },
            }
        }
    }

    /// The bullet or the number of a paragraph in a list, with where its
    /// text starts and how much room the bullet has before it.
    fn bullet(
        &self,
        list: &InList<'t>,
        counts: &mut [u64; 10],
        text_colour: u32,
    ) -> Option<(Bullet, f32, f32)> {
        let depth = list.depth.clamp(1, 10);
        let level = list.style?.elements().find(|level| {
            level.number::<usize>("text:level") == Some(depth)
                && matches!(
                    level.name,
                    "text:list-level-style-bullet" | "text:list-level-style-number"
                )
        })?;
        let text = if level.name == "text:list-level-style-number" {
            let format = level.get("style:num-format").unwrap_or_default();
            counts[depth - 1] += 1;
            counts[depth..].fill(0);
            let count =
                level.number::<u64>("text:start-value").unwrap_or(1) + counts[depth - 1] - 1;
            let figure = match &*format {
                "" => return None,
                "a" => in_letters(count),
                "A" => in_letters(count).to_uppercase(),
                "i" => in_roman(count),
                "I" => in_roman(count).to_uppercase(),
                _ => count.to_string(),
            };
            format!(
                "{}{figure}{}",
                level.get("style:num-prefix").unwrap_or_default(),
                level.get("style:num-suffix").unwrap_or_default()
            )
        } else {
            let letters = level.child(LETTERS);
            bullet_sign(
                &level.get("text:bullet-char")?,
                letters
                    .and_then(|letters| letters.get("fo:font-family"))
                    .as_deref(),
            )
        };
        if text.trim().is_empty() {
            return None;
        }
        let letters = level.child(LETTERS);
        let room = level.child("style:list-level-properties");
        let aligned = room.and_then(|room| room.child("style:list-level-label-alignment"));
        let measure = |from: Option<Found<'t>>, name: &str| {
            from.and_then(|from| length(&from.get(name)?)).unwrap_or(0.)
        };
        let (left, hang) = match aligned {
            Some(aligned) => (
                measure(Some(aligned), "fo:margin-left"),
                -measure(Some(aligned), "fo:text-indent"),
            ),
            None => {
                let hang = measure(room, "text:min-label-width");
                (measure(room, "text:space-before") + hang, hang)
            }
        };
        let bullet = Bullet {
            text,
            colour: letters
                .and_then(|letters| colour(&letters.get("fo:color")?))
                .unwrap_or(text_colour),
            scale: letters
                .and_then(|letters| share(&letters.get("fo:font-size")?))
                .unwrap_or(1.)
                .clamp(0.25, 4.),
        };
        Some((bullet, left.max(0.), hang.max(0.)))
    }

    /// The paragraphs below a text box, a shape or a cell, lists and all.
    #[allow(clippy::too_many_arguments)]
    fn paragraphs(
        &self,
        holder: Found<'t>,
        base: &[Found<'t>],
        outline: bool,
        list: Option<InList<'t>>,
        counts: &mut [u64; 10],
        on_dark: bool,
        found: &mut Vec<Paragraph>,
    ) {
        let mut list = list;
        for element in holder.elements() {
            if found.len() >= MOST_PARAGRAPHS {
                return;
            }
            match element.name {
                "text:p" | "text:h" => {
                    let depth = list.as_ref().map_or(0, |list| list.depth);
                    // A deeper level of an outline has a style of its own
                    // on the master, named after the first.
                    let deeper = (outline && depth >= 2)
                        .then(|| {
                            let first = base.iter().find_map(|style| {
                                let name = style.get("style:name")?;
                                Some(name.strip_suffix("-outline1")?.to_string())
                            })?;
                            Some(self.book.chain(
                                Scope::Masters,
                                "presentation",
                                Some(format!("{first}-outline{depth}").into()),
                            ))
                        })
                        .flatten();
                    let mut cascade = Cascade(vec![
                        deeper.unwrap_or_else(|| base.to_vec()),
                        self.book
                            .chain(self.scope, "paragraph", element.get("text:style-name")),
                    ]);
                    let mut runs = Vec::new();
                    self.inline(element, &mut cascade, &mut runs, on_dark, 0);
                    let worded = runs.iter().any(|run| !run.text.trim().is_empty());
                    let get = |name: &str| cascade.get(PARAGRAPH, name);
                    let measure = |name: &str| get(name).and_then(|said| length(&said));
                    let size = runs.first().map_or_else(|| cascade.size(), |run| run.size);
                    let numbered = get("text:enable-numbering").as_deref() != Some("false");
                    let marked = list
                        .as_mut()
                        .is_some_and(|list| std::mem::take(&mut list.marked));
                    let bullet = list
                        .as_ref()
                        .filter(|_| marked && worded && numbered)
                        .and_then(|list| {
                            let colour = runs.first().map_or(BLACK, |run| run.colour);
                            self.bullet(list, counts, colour)
                        });
                    let margin = measure("fo:margin-left").unwrap_or(0.);
                    let indent = measure("fo:text-indent").unwrap_or(0.);
                    let (bullet, left, hang) = match bullet {
                        Some((bullet, left, hang)) if left > 0. || hang > 0. => {
                            (Some(bullet), left, hang)
                        }
                        Some((bullet, ..)) if indent < 0. => (Some(bullet), margin, -indent),
                        Some((bullet, ..)) => (Some(bullet), margin + indent, 0.),
                        None => (None, margin + indent, 0.),
                    };
                    let (leading, fixed) = match get("fo:line-height") {
                        Some(height) => match (share(&height), length(&height)) {
                            (Some(by), _) => (1.2 * by.clamp(0.5, 5.), false),
                            (_, Some(tall)) => (tall.max(1.), true),
                            _ => (1.2, false),
                        },
                        None => (1.2, false),
                    };
                    found.push(Paragraph {
                        runs,
                        align: match get("fo:text-align").as_deref() {
                            Some("center") => Align::Centre,
                            Some("end" | "right") => Align::Right,
                            _ => Align::Left,
                        },
                        left: left.max(0.),
                        hang: hang.max(0.),
                        bullet,
                        leading,
                        fixed,
                        before: measure("fo:margin-top").unwrap_or(0.).max(0.),
                        after: measure("fo:margin-bottom").unwrap_or(0.).max(0.),
                        size,
                    });
                }
                "text:list" => {
                    let depth = list.as_ref().map_or(0, |list| list.depth) + 1;
                    if depth > 10 {
                        continue;
                    }
                    let style = element
                        .get("text:style-name")
                        .and_then(|name| self.book.style(self.scope, "list", &name))
                        .or(list.as_ref().and_then(|list| list.style))
                        // The list an outline is drawn with is in the style
                        // of its frame.
                        .or_else(|| {
                            base.iter()
                                .find_map(|style| style.child(GRAPHIC)?.child("text:list-style"))
                        });
                    for item in element.elements() {
                        let inner = InList {
                            style,
                            depth,
                            marked: item.name == "text:list-item",
                        };
                        self.paragraphs(item, base, outline, Some(inner), counts, on_dark, found);
                    }
                }
                _ => {}
            }
        }
    }

    /// The text below an element, in the room the styles of `chain` give it.
    fn text(&self, holder: Found<'t>, chain: &[Found<'t>], outline: bool, on_dark: bool) -> Text {
        let mut text = Text::default();
        let get = |name: &str| said(chain, GRAPHIC, name);
        text.anchor = match get("draw:textarea-vertical-align").as_deref() {
            Some("middle") => Anchor::Middle,
            Some("bottom") => Anchor::Bottom,
            _ => Anchor::Top,
        };
        let sides = [
            "fo:padding-left",
            "fo:padding-top",
            "fo:padding-right",
            "fo:padding-bottom",
        ];
        for (inset, side) in text.insets.iter_mut().zip(sides) {
            if let Some(said) = get(side).and_then(|said| length(&said)) {
                *inset = said.max(0.);
            }
        }
        text.wraps = get("fo:wrap-option").as_deref() != Some("no-wrap");
        let mut counts = [0; 10];
        self.paragraphs(
            holder,
            chain,
            outline,
            None,
            &mut counts,
            on_dark,
            &mut text.paragraphs,
        );
        text
    }

    fn table(&self, element: Found<'t>, frame: &Frame) -> Table {
        let scope = self.scope;
        let styled = |family: &str, kind: &str, of: Found<'t>, name: &str| {
            let chain = self.book.chain(scope, family, of.get("table:style-name"));
            said(&chain, kind, name).and_then(|said| length(&said))
        };
        let mut columns = Vec::new();
        for column in element.all("table:table-column") {
            let wide = styled(
                "table-column",
                "style:table-column-properties",
                column,
                "style:column-width",
            );
            let times = column
                .number::<usize>("table:number-columns-repeated")
                .unwrap_or(1);
            for _ in 0..times.min(MOST_TABLE_COLUMNS - columns.len().min(MOST_TABLE_COLUMNS)) {
                columns.push(wide.unwrap_or(0.).max(0.));
            }
        }
        let wide: f32 = columns.iter().sum();
        if wide > 0. && frame.w > 0. {
            columns
                .iter_mut()
                .for_each(|column| *column *= frame.w / wide);
        } else {
            let even = frame.w / columns.len().max(1) as f32;
            columns.iter_mut().for_each(|column| *column = even);
        }
        // What the design of the table gives a cell that says nothing: the
        // look of the first row, of every other row, and of all of them.
        let template = element
            .get("table:template-name")
            .and_then(|name| self.book.named.get(&format!("template/{name}")).copied());
        let uses = |name: &str| element.get(name).as_deref() == Some("true");
        let part = |name: &str| {
            let style = template?.child(name)?;
            let name = style
                .get("table:style-name")
                .or_else(|| style.get("text:style-name"))?;
            Some(self.book.chain(Scope::Masters, "table-cell", Some(name)))
        };
        let mut line = None;
        let rows = element
            .all("table:table-row")
            .take(MOST_TABLE_ROWS)
            .enumerate()
            .map(|(down, row)| {
                let design = (uses("table:use-first-row-styles") && down == 0)
                    .then(|| part("table:first-row"))
                    .flatten()
                    .or_else(|| {
                        (uses("table:use-banding-rows-styles") && down % 2 == 1)
                            .then(|| part("table:odd-rows"))
                            .flatten()
                    })
                    .or_else(|| part("table:body"))
                    .unwrap_or_default();
                let cells = row
                    .all("table:table-cell")
                    .take(MOST_TABLE_COLUMNS)
                    .map(|cell| {
                        let mut chain = match cell.get("table:style-name") {
                            Some(name) => self.book.chain(scope, "table-cell", Some(name)),
                            None => Vec::new(),
                        };
                        chain.extend(&design);
                        if line.is_none() {
                            line = said(&chain, "style:table-cell-properties", "fo:border")
                                .or_else(|| said(&chain, GRAPHIC, "fo:border"))
                                .map(|border| border.split(' ').find_map(colour));
                        }
                        let fill = match said(&chain, GRAPHIC, "draw:fill").as_deref() {
                            Some("solid") => said(&chain, GRAPHIC, "draw:fill-color")
                                .and_then(|said| colour(&said)),
                            _ => None,
                        };
                        let on_dark = fill.map_or(self.on_dark, dark);
                        Cell {
                            span: cell
                                .number::<usize>("table:number-columns-spanned")
                                .unwrap_or(1)
                                .clamp(1, 64),
                            fill,
                            text: self.text(cell, &chain, false, on_dark),
                        }
                    })
                    .collect();
                Row {
                    height: styled(
                        "table-row",
                        "style:table-row-properties",
                        row,
                        "style:row-height",
                    )
                    .unwrap_or(0.)
                    .max(0.),
                    cells,
                }
            })
            .collect();
        Table {
            columns,
            rows,
            line: line.unwrap_or(Some(
                if self.on_dark { WHITE } else { BLACK } & !0xff | 0x66,
            )),
        }
    }

    /// The shapes below a page, a master page or a group.
    fn shapes(&self, parent: Found<'t>, deck: &mut Deck, found: &mut Vec<Shape>, depth: usize) {
        for element in parent.elements() {
            if found.len() >= MOST_SHAPES {
                return;
            }
            // The placeholders of a master are where a page looks things
            // up, and an empty one of a page asks for a click.
            if (self.scope == Scope::Masters && element.get("presentation:class").is_some())
                || element.get("presentation:placeholder").as_deref() == Some("true")
            {
                continue;
            }
            match element.name {
                "draw:g" | "draw:a" if depth < 24 => self.shapes(element, deck, found, depth + 1),
                "draw:frame" | "draw:custom-shape" | "draw:rect" | "draw:ellipse"
                | "draw:circle" | "draw:line" | "draw:connector" => {
                    found.extend(self.shape(element, deck));
                }
                _ => {}
            }
        }
    }

    fn shape(&self, element: Found<'t>, deck: &mut Deck) -> Option<Shape> {
        let measure = |name: &str| element.get(name).and_then(|said| length(&said));
        let chain = match element.get("presentation:style-name") {
            Some(name) => self.book.chain(self.scope, "presentation", Some(name)),
            None => self
                .book
                .chain(self.scope, "graphic", element.get("draw:style-name")),
        };
        let mut line = self.line(&chain);
        if matches!(element.name, "draw:line" | "draw:connector") {
            // A straight line is a box as thin as the line is wide. One
            // that slants is left out.
            let (colour, width) = line?;
            let (x1, y1) = (measure("svg:x1")?, measure("svg:y1")?);
            let (x2, y2) = (measure("svg:x2")?, measure("svg:y2")?);
            let frame = if (y1 - y2).abs() <= 1. {
                Frame {
                    x: x1.min(x2),
                    y: y1 - width / 2.,
                    w: (x1 - x2).abs(),
                    h: width,
                }
            } else if (x1 - x2).abs() <= 1. {
                Frame {
                    x: x1 - width / 2.,
                    y: y1.min(y2),
                    w: width,
                    h: (y1 - y2).abs(),
                }
            } else {
                return None;
            };
            return frame.sound().then_some(Shape {
                frame,
                fill: Fill::Solid(colour),
                ..Shape::default()
            });
        }
        // A shape that is moved by a transform says where in it.
        let moved = element.get("draw:transform").and_then(|transform| {
            let inside = transform.rsplit_once("translate")?.1;
            let inside = inside.trim_start().strip_prefix('(')?.split(')').next()?;
            let mut sides = inside.split([' ', ',']).filter(|side| !side.is_empty());
            Some((length(sides.next()?)?, length(sides.next()?)?))
        });
        let frame = Frame {
            x: measure("svg:x").or(moved.map(|moved| moved.0))?,
            y: measure("svg:y").or(moved.map(|moved| moved.1))?,
            w: measure("svg:width")?,
            h: measure("svg:height").unwrap_or(0.),
        };
        if !frame.sound() {
            return None;
        }
        let mut fill = self.fill(&chain, GRAPHIC, frame.w, deck);
        let on_dark = match fill {
            Fill::Solid(colour) if colour & 0xff > 0x7f => dark(colour),
            _ => self.on_dark,
        };
        let outline = element.get("presentation:class").as_deref() == Some("outline");
        let mut inside = Inside::Nothing;
        let mut round = Round::Square;
        if element.name == "draw:frame" {
            if let Some(cells) = element.child("table:table") {
                inside = Inside::Table(self.table(cells, &frame));
            } else if let Some(holder) = element.child("draw:text-box") {
                let mut text = self.text(holder, &chain, outline, on_dark);
                let get = |name: &str| said(&chain, GRAPHIC, name);
                if get("draw:fit-to-size").as_deref() == Some("shrink-to-fit")
                    || get("style:shrink-to-fit").as_deref() == Some("true")
                {
                    text.shrink_into(frame.w, frame.h);
                }
                inside = Inside::Text(text);
            } else {
                // Of several pictures of the same thing, one that is
                // decoded: a drawing comes with a copy in pixels.
                let parts: Vec<String> = element
                    .all("draw:image")
                    .filter_map(|image| part_of(&image.get("xlink:href")?))
                    .collect();
                let part = parts
                    .iter()
                    .find(|part| crate::ooxml::decodable(part))
                    .or(parts.iter().find(|part| !part.contains('.')))?;
                fill = Fill::Picture(deck.picture(part, [0.; 4], frame.w / self.width.max(1.)));
            }
        } else {
            let known = match element.name {
                "draw:rect" => {
                    if let Some(radius) = measure("draw:corner-radius") {
                        round = Round::By(radius.max(0.));
                    }
                    true
                }
                "draw:ellipse" | "draw:circle" => {
                    round = Round::Full;
                    true
                }
                _ => match element
                    .child("draw:enhanced-geometry")
                    .and_then(|form| form.get("draw:type"))
                    .as_deref()
                {
                    Some("rectangle") => true,
                    Some("round-rectangle") => {
                        round = Round::By(frame.w.min(frame.h) / 6.);
                        true
                    }
                    Some("ellipse") => {
                        round = Round::Full;
                        true
                    }
                    _ => false,
                },
            };
            let text = self.text(element, &chain, false, on_dark);
            // A shape that is drawn another way would be a box that is not
            // there. With words in it, the box keeps them readable.
            if !known && text.is_empty() {
                return None;
            }
            inside = Inside::Text(text);
        }
        if matches!(&inside, Inside::Text(text) if text.is_empty()) {
            inside = Inside::Nothing;
        }
        if fill == Fill::None && line.is_none() && inside == Inside::Nothing {
            return None;
        }
        Some(Shape {
            frame,
            fill,
            line: line.take(),
            round,
            inside,
        })
    }
}

/// The path in the zip of a picture a page points at. One that is anywhere
/// else is never fetched.
pub(crate) fn part_of(link: &str) -> Option<String> {
    let link = link.trim().trim_start_matches("./");
    (!link.is_empty() && !link.contains(':') && !link.starts_with(['/', '.', '#']))
        .then(|| link.to_string())
}

fn master_of<'t>(book: &Book<'t>, page: Found<'t>) -> Option<Found<'t>> {
    let name = page.get("draw:master-page-name")?;
    book.named.get(&format!("master/{name}")).copied()
}

/// A page as a slide: what its master puts behind it, then its own
/// frames. `number` is that of the page, from one.
fn slide_of<'t>(book: &Book<'t>, page: Found<'t>, number: usize, deck: &mut Deck) -> Slide {
    const PAGE: &str = "style:drawing-page-properties";
    let master = master_of(book, page);
    let own = book.chain(Scope::Pages, "drawing-page", page.get("draw:style-name"));
    let above = book.chain(
        Scope::Masters,
        "drawing-page",
        master.and_then(|master| master.get("draw:style-name")),
    );
    let mut scene = Scene {
        book,
        scope: Scope::Pages,
        number,
        width: deck.size.0,
        on_dark: false,
    };
    let wide = deck.size.0;
    let ground = [&own, &above]
        .into_iter()
        .map(|chain| scene.fill(chain, PAGE, wide, deck))
        .find(|ground| *ground != Fill::None)
        .unwrap_or(Fill::Solid(WHITE));
    scene.on_dark = match ground {
        Fill::Solid(colour) => dark(colour),
        Fill::Blend(from, to, _) => dark(from) && dark(to),
        _ => false,
    };
    let mut shapes = Vec::new();
    let shows = said(&own, PAGE, "presentation:background-objects-visible");
    if let Some(master) = master.filter(|_| shows.as_deref() != Some("false")) {
        scene.scope = Scope::Masters;
        scene.shapes(master, deck, &mut shapes, 0);
        scene.scope = Scope::Pages;
    }
    scene.shapes(page, deck, &mut shapes, 0);
    Slide { ground, shapes }
}

/// How many pages are looked for in one go.
const STEP: usize = 64;

/// A presentation that is open: its styles, and where each page that was
/// found so far is in `content.xml`. The pages are found a few at a time,
/// and a page is only read into a tree when its slide is asked for.
struct Opened<'s, 't> {
    book: &'s Book<'t>,
    size: (f32, f32),
    /// Goes through what is after the pages found so far.
    rest: Inner<'t>,
    /// The source of each page found.
    pages: Vec<&'t str>,
    /// The pages are all found, and whether they are all the file has.
    whole: Option<bool>,
}

impl Opened<'_, '_> {
    /// Looks for that many pages more.
    fn look(&mut self, most: usize) {
        let mut found = 0;
        while self.whole.is_none() && found < most {
            match self.rest.next() {
                None => self.whole = Some(true),
                Some(("draw:page", _)) if self.pages.len() >= MOST_SLIDES => {
                    self.whole = Some(false);
                }
                Some(("draw:page", source)) => {
                    self.pages.push(source);
                    found += 1;
                }
                Some(_) => {}
            }
        }
    }
}

impl Reader for Opened<'_, '_> {
    fn size(&self) -> (f32, f32) {
        self.size
    }

    fn find(&mut self) -> (usize, Option<bool>) {
        self.look(STEP);
        (self.pages.len(), self.whole)
    }

    fn slide(&mut self, index: usize, deck: &mut Deck) -> Slide {
        let tree = self.pages.get(index).map(|source| Element::parse(source));
        match tree.as_ref().and_then(|tree| tree.child("draw:page")) {
            Some(page) => slide_of(self.book, page, index + 1, deck),
            None => Slide {
                ground: Fill::Solid(WHITE),
                shapes: Vec::new(),
            },
        }
    }
}

/// Opens the presentation in a package for `serve`, which asks it for
/// the slides it wants for as long as it wants any. Both files are taken
/// out of the zip whole and the styles of both are read at once, since
/// any page may name any of them. The pages are the last thing in
/// `content.xml`: they are not looked through here.
fn opened<R: std::io::Read + Seek>(
    package: &mut Package<R>,
    serve: &mut dyn FnMut(&mut dyn Reader),
) -> Option<()> {
    let (content, _) = package.text("content.xml")?;
    let styles = package
        .text("styles.xml")
        .map(|(styles, _)| styles)
        .unwrap_or_default();
    let (before, body) = content.split_at(content.find("<office:body")?);
    if !body.contains("<office:presentation") {
        return None;
    }
    let before = Element::parse(before);
    let styles = Element::parse(&styles);
    let book = Book::new(&before, &styles);
    let mut opened = Opened {
        book: &book,
        size: (793.7, 595.3),
        rest: each(body, "office:presentation"),
        pages: Vec::new(),
        whole: None,
    };
    // Every page is as large as the layout of the first master says.
    opened.look(1);
    let first = opened.pages.first().map(|source| Element::parse(source));
    let layout = first
        .as_ref()
        .and_then(|tree| tree.child("draw:page"))
        .and_then(|page| master_of(&book, page))
        .or_else(|| {
            book.named
                .iter()
                .find_map(|(key, master)| key.starts_with("master/").then_some(*master))
        })
        .and_then(|master| master.get("style:page-layout-name"))
        .and_then(|name| book.of_masters.get(&format!("layout/{name}")))
        .and_then(|layout| layout.child("style:page-layout-properties"));
    if let Some(layout) = layout {
        let side = |name: &str| {
            layout
                .get(name)
                .and_then(|side| length(&side))
                .filter(|side| (10. ..=20_000.).contains(side))
        };
        if let (Some(wide), Some(tall)) = (side("fo:page-width"), side("fo:page-height")) {
            opened.size = (wide, tall);
        }
    }
    serve(&mut opened);
    Some(())
}

/// Opens a presentation for `serve`. `None` when the file is not one.
pub fn open(path: &Path, serve: &mut dyn FnMut(&mut dyn Reader)) -> Option<()> {
    let file = BufReader::new(File::open(path).ok()?);
    opened(&mut Package::open(file)?, serve)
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
        let mut read = None;
        opened(package, &mut |reader| {
            read = Some(crate::slides::whole(reader));
        })?;
        read
    }

    const STYLES: &str = r##"<office:document-styles>
      <office:styles>
        <draw:fill-image draw:name="Sky" xlink:href="Pictures/sky.jpg"/>
        <draw:gradient draw:name="Dusk" draw:start-color="#000080" draw:end-color="#ff8000" draw:angle="900"/>
        <style:default-style style:family="graphic">
          <style:text-properties fo:font-size="18pt" fo:font-family="'Liberation Sans'" style:use-window-font-color="true"/>
        </style:default-style>
        <style:style style:name="standard" style:family="graphic">
          <style:graphic-properties draw:stroke="solid" svg:stroke-width="0.035cm" svg:stroke-color="#3465a4"
            draw:fill="solid" draw:fill-color="#729fcf" fo:padding-left="0.25cm" fo:padding-top="0.125cm"/>
        </style:style>
        <style:style style:name="Default-title" style:family="presentation">
          <style:graphic-properties draw:stroke="none" draw:fill="none" draw:textarea-vertical-align="middle"/>
          <style:paragraph-properties fo:text-align="center"/>
          <style:text-properties fo:font-size="44pt" fo:color="#ffffff" fo:font-weight="bold"/>
        </style:style>
        <style:style style:name="Default-outline1" style:family="presentation">
          <style:graphic-properties draw:stroke="none" draw:fill="none">
            <text:list-style style:name="Default-outline1">
              <text:list-level-style-bullet text:level="1" text:bullet-char="&#9679;">
                <style:list-level-properties text:space-before="0.3cm" text:min-label-width="0.9cm"/>
                <style:text-properties fo:font-family="StarSymbol" fo:font-size="45%"/>
              </text:list-level-style-bullet>
              <text:list-level-style-bullet text:level="2" text:bullet-char="&#8211;">
                <style:list-level-properties text:space-before="1.5cm" text:min-label-width="0.9cm"/>
                <style:text-properties fo:color="#ff0000" fo:font-size="75%"/>
              </text:list-level-style-bullet>
            </text:list-style>
          </style:graphic-properties>
          <style:paragraph-properties fo:margin-top="0.5cm" fo:line-height="90%"/>
          <style:text-properties fo:font-size="32pt"/>
        </style:style>
        <style:style style:name="Default-outline2" style:family="presentation" style:parent-style-name="Default-outline1">
          <style:text-properties fo:font-size="28pt" fo:font-style="italic"/>
        </style:style>
      </office:styles>
      <office:automatic-styles>
        <style:page-layout style:name="PM1">
          <style:page-layout-properties fo:page-width="28cm" fo:page-height="15.75cm"/>
        </style:page-layout>
        <style:style style:name="Mdp1" style:family="drawing-page">
          <style:drawing-page-properties draw:fill="solid" draw:fill-color="#000033"/>
        </style:style>
        <style:style style:name="gr1" style:family="graphic" style:parent-style-name="standard">
          <style:graphic-properties draw:stroke="none" draw:fill="solid" draw:fill-color="#00ff00" draw:opacity="50%"/>
        </style:style>
      </office:automatic-styles>
      <office:master-styles>
        <style:master-page style:name="Default" style:page-layout-name="PM1" draw:style-name="Mdp1">
          <draw:frame presentation:style-name="Default-title" presentation:class="title"
            svg:x="1cm" svg:y="1cm" svg:width="26cm" svg:height="3cm">
            <draw:text-box><text:p>Click to edit the title</text:p></draw:text-box></draw:frame>
          <draw:custom-shape draw:style-name="gr1" svg:x="0cm" svg:y="14.75cm" svg:width="28cm" svg:height="1cm">
            <draw:enhanced-geometry draw:type="rectangle"/></draw:custom-shape>
        </style:master-page>
      </office:master-styles></office:document-styles>"##;

    fn content(pages: &str) -> String {
        format!(
            r##"<office:document-content><office:automatic-styles>
              <style:style style:name="dp1" style:family="drawing-page">
                <style:drawing-page-properties presentation:background-objects-visible="true"/></style:style>
              <style:style style:name="dp2" style:family="drawing-page">
                <style:drawing-page-properties draw:fill="bitmap" draw:fill-image-name="Sky"
                  presentation:background-objects-visible="false"/></style:style>
              <style:style style:name="dp3" style:family="drawing-page">
                <style:drawing-page-properties draw:fill="gradient" draw:fill-gradient-name="Dusk"/></style:style>
              <style:style style:name="pr1" style:family="presentation" style:parent-style-name="Default-title">
                <style:graphic-properties fo:min-height="3cm"/></style:style>
              <style:style style:name="pr2" style:family="presentation" style:parent-style-name="Default-outline1"/>
              <style:style style:name="gr1" style:family="graphic" style:parent-style-name="standard">
                <style:graphic-properties draw:fill="none" draw:stroke="none" draw:textarea-vertical-align="bottom"
                  fo:padding-left="0cm" fo:wrap-option="no-wrap"/></style:style>
              <style:style style:name="gr2" style:family="graphic" style:parent-style-name="standard"/>
              <style:style style:name="P1" style:family="paragraph">
                <style:paragraph-properties fo:text-align="end" fo:margin-left="1cm" fo:text-indent="0cm" fo:line-height="1cm"/>
                <style:text-properties fo:font-size="20pt"/></style:style>
              <style:style style:name="T1" style:family="text">
                <style:text-properties fo:color="#ffff00" fo:font-weight="normal" style:text-underline-style="solid"
                  fo:font-family="Carlito"/></style:style>
              <text:list-style style:name="L1">
                <text:list-level-style-number text:level="1" style:num-format="a" style:num-suffix=")" text:start-value="3">
                  <style:list-level-properties text:list-level-position-and-space-mode="label-alignment">
                    <style:list-level-label-alignment fo:margin-left="1.5cm" fo:text-indent="-1cm"/>
                  </style:list-level-properties></text:list-level-style-number></text:list-style>
            </office:automatic-styles><office:body><office:presentation>{pages}</office:presentation></office:body>
            </office:document-content>"##
        )
    }

    fn text_of(shape: &Shape) -> &Text {
        match &shape.inside {
            Inside::Text(text) => text,
            other => panic!("no text: {other:?}"),
        }
    }

    fn close(one: f32, other: f32) -> bool {
        (one - other).abs() < 0.01
    }

    #[test]
    fn lengths_and_colours_are_read() {
        assert!(close(length("2.54cm").unwrap(), 72.));
        assert!(close(length(" 25.4mm ").unwrap(), 72.));
        assert_eq!(length("0.5in"), Some(36.));
        assert_eq!(length("18pt"), Some(18.));
        assert_eq!(length("96px"), Some(72.));
        assert_eq!(length("90%"), None);
        assert_eq!(length("wide"), None);
        assert_eq!(share("45%"), Some(0.45));
        assert_eq!(colour("#3465a4"), Some(0x3465A4FF));
        assert_eq!(colour("transparent"), None);
        assert!(dark(0x000033FF) && !dark(0xFFFF00FF));
        assert_eq!(
            part_of("./Pictures/a.png").as_deref(),
            Some("Pictures/a.png")
        );
        assert_eq!(part_of("https://example.com/a.png"), None);
        assert_eq!(part_of("../a.png"), None);
    }

    #[test]
    fn a_page_takes_its_look_from_the_styles_it_names_and_their_parents() {
        let pages = r#"<draw:page draw:name="page1" draw:style-name="dp1" draw:master-page-name="Default">
            <draw:frame presentation:style-name="pr1" presentation:class="title"
              svg:x="2.54cm" svg:y="1in" svg:width="254mm" svg:height="72pt">
              <draw:text-box><text:p>The <text:span text:style-name="T1">sea  &amp;
                 sky</text:span><text:line-break/>slide <text:page-number>&lt;number&gt;</text:page-number></text:p></draw:text-box></draw:frame>
            <draw:frame presentation:style-name="pr2" presentation:class="outline"
              svg:x="1cm" svg:y="5cm" svg:width="26cm" svg:height="9cm"><draw:text-box>
              <text:list><text:list-item><text:p>First</text:p>
                <text:list><text:list-item><text:p>Under it</text:p></text:list-item></text:list></text:list-item>
                <text:list-header><text:p>No bullet</text:p></text:list-header></text:list>
              </draw:text-box></draw:frame>
            <draw:frame presentation:style-name="pr2" presentation:class="outline" presentation:placeholder="true"
              svg:x="1cm" svg:y="5cm" svg:width="26cm" svg:height="9cm"><draw:text-box/></draw:frame>
            <presentation:notes><draw:frame svg:x="1cm" svg:y="1cm" svg:width="1cm" svg:height="1cm">
              <draw:text-box><text:p>Notes</text:p></draw:text-box></draw:frame></presentation:notes>
          </draw:page>"#;
        let mut package = package(&[("content.xml", &content(pages)), ("styles.xml", STYLES)]);
        let deck = deck(&mut package).unwrap();
        assert!(close(deck.size.0, 793.70) && close(deck.size.1, 446.46));
        let slide = &deck.slides[0];
        // The ground of the master page, and the bar it draws behind: its
        // placeholder for a title is not drawn.
        assert_eq!(slide.ground, Fill::Solid(0x000033FF));
        assert_eq!(slide.shapes.len(), 3);
        assert_eq!(slide.shapes[0].fill, Fill::Solid(0x00FF0080));
        assert_eq!(slide.shapes[0].line, None);

        let title = &slide.shapes[1];
        assert!(close(title.frame.x, 72.) && close(title.frame.y, 72.));
        assert!(close(title.frame.w, 720.) && close(title.frame.h, 72.));
        assert_eq!((title.fill, title.line), (Fill::None, None));
        let text = text_of(title);
        assert_eq!(text.anchor, Anchor::Middle);
        let paragraph = &text.paragraphs[0];
        assert_eq!(paragraph.align, Align::Centre);
        let runs: Vec<(&str, f32, bool, u32)> = paragraph
            .runs
            .iter()
            .map(|run| (run.text.as_str(), run.size, run.bold, run.colour))
            .collect();
        assert_eq!(
            runs,
            [
                ("The ", 44., true, 0xFFFFFFFF),
                ("sea & sky", 44., false, 0xFFFF00FF),
                ("\n", 44., true, 0xFFFFFFFF),
                ("slide ", 44., true, 0xFFFFFFFF),
                ("1", 44., true, 0xFFFFFFFF),
            ]
        );
        assert!(paragraph.runs[1].underline && !paragraph.runs[0].underline);
        assert_eq!(paragraph.runs[1].family.as_deref(), Some("Calibri"));
        assert_eq!(paragraph.runs[0].family.as_deref(), Some("Arial"));

        // The outline: the bullets and indents of the list in the style of
        // the master, and for the second level the style named after it.
        let text = text_of(&slide.shapes[2]);
        assert_eq!(text.paragraphs.len(), 3);
        let first = &text.paragraphs[0];
        let bullet = first.bullet.as_ref().unwrap();
        assert_eq!((bullet.text.as_str(), bullet.scale), ("\u{25cf}", 0.45));
        assert!(close(first.left, 1.2 / 2.54 * 72.) && close(first.hang, 0.9 / 2.54 * 72.));
        assert!(close(first.before, 0.5 / 2.54 * 72.) && close(first.leading, 1.08));
        // Text that leaves its colour to the program is white on the dark
        // ground of this slide.
        assert_eq!((first.runs[0].size, first.runs[0].colour), (32., WHITE));
        let second = &text.paragraphs[1];
        assert_eq!((second.runs[0].size, second.runs[0].italic), (28., true));
        let bullet = second.bullet.as_ref().unwrap();
        assert_eq!(
            (bullet.text.as_str(), bullet.colour),
            ("\u{2013}", 0xFF0000FF)
        );
        assert!(close(second.left, 2.4 / 2.54 * 72.));
        assert_eq!(text.paragraphs[2].bullet, None);
    }

    #[test]
    fn pictures_shapes_and_grounds_of_a_page_of_its_own() {
        let pages = r#"<draw:page draw:style-name="dp2" draw:master-page-name="Default">
            <draw:frame draw:style-name="gr1" svg:x="0cm" svg:y="0cm" svg:width="14cm" svg:height="5cm">
              <draw:image xlink:href="Pictures/chart.svg"/><draw:image xlink:href="Pictures/chart.png"/></draw:frame>
            <draw:frame draw:style-name="gr1" svg:x="0cm" svg:y="0cm" svg:width="7cm" svg:height="5cm">
              <draw:image xlink:href="https://example.com/far.png"/></draw:frame>
            <draw:g><draw:custom-shape draw:style-name="gr2" svg:x="2.54cm" svg:y="2.54cm" svg:width="5.08cm" svg:height="2.54cm">
              <text:p text:style-name="P1">Boxed</text:p>
              <text:list text:style-name="L1"><text:list-item><text:p>third</text:p></text:list-item>
                <text:list-item><text:p>fourth</text:p></text:list-item></text:list>
              <draw:enhanced-geometry draw:type="ellipse"/></draw:custom-shape></draw:g>
            <draw:custom-shape draw:style-name="gr2" svg:x="0cm" svg:y="0cm" svg:width="1cm" svg:height="1cm">
              <draw:enhanced-geometry draw:type="right-arrow"/></draw:custom-shape>
            <draw:frame draw:style-name="gr1" svg:width="5cm" svg:height="1cm"
              draw:transform="rotate (0.1) translate (2.54cm 5.08cm)">
              <draw:text-box><text:p>Moved</text:p></draw:text-box></draw:frame>
            <draw:line draw:style-name="gr2" svg:x1="1in" svg:y1="2in" svg:x2="3in" svg:y2="2in"/>
            <draw:line draw:style-name="gr2" svg:x1="1in" svg:y1="2in" svg:x2="3in" svg:y2="3in"/>
          </draw:page>
          <draw:page draw:style-name="dp3" draw:master-page-name="Default"/>"#;
        let mut package = package(&[("content.xml", &content(pages)), ("styles.xml", STYLES)]);
        let deck = deck(&mut package).unwrap();
        let slide = &deck.slides[0];
        // A picture for a ground, and nothing of the master behind.
        assert_eq!(slide.ground, Fill::Picture(0));
        assert_eq!(deck.pictures[0].part, "Pictures/sky.jpg");
        assert_eq!(slide.shapes.len(), 4);
        // The copy in pixels of a drawing, and nothing from the network.
        assert_eq!(slide.shapes[0].fill, Fill::Picture(1));
        assert_eq!(deck.pictures[1].part, "Pictures/chart.png");
        assert!(close(deck.pictures[1].share, 0.5));

        let boxed = &slide.shapes[1];
        assert_eq!(boxed.round, Round::Full);
        assert_eq!(boxed.fill, Fill::Solid(0x729FCFFF));
        let (colour, width) = boxed.line.unwrap();
        assert!(colour == 0x3465A4FF && close(width, 0.035 / 2.54 * 72.));
        let text = text_of(boxed);
        assert!(close(text.insets[0], 0.25 / 2.54 * 72.) && close(text.insets[2], 7.2));
        let paragraph = &text.paragraphs[0];
        assert_eq!((paragraph.align, paragraph.fixed), (Align::Right, true));
        assert!(close(paragraph.left, 28.35) && close(paragraph.leading, 28.35));
        // Dark text on the light fill of the shape.
        assert_eq!(
            (paragraph.runs[0].size, paragraph.runs[0].colour),
            (20., BLACK)
        );
        let counted: Vec<&str> = text.paragraphs[1..]
            .iter()
            .map(|paragraph| paragraph.bullet.as_ref().unwrap().text.as_str())
            .collect();
        assert_eq!(counted, ["c)", "d)"]);
        assert!(close(text.paragraphs[1].left, 1.5 / 2.54 * 72.));
        assert!(close(text.paragraphs[1].hang, 1. / 2.54 * 72.));

        let moved = &slide.shapes[2];
        assert!(close(moved.frame.x, 72.) && close(moved.frame.y, 144.));
        let text = text_of(moved);
        assert_eq!(
            (text.anchor, text.wraps, text.insets[0]),
            (Anchor::Bottom, false, 0.)
        );
        // A straight line is a thin box, and one that slants is left out.
        let line = &slide.shapes[3];
        assert_eq!(line.fill, Fill::Solid(0x3465A4FF));
        assert!(close(line.frame.x, 72.) && close(line.frame.w, 144.) && line.frame.h < 1.5);

        assert_eq!(
            deck.slides[1].ground,
            Fill::Blend(0x000080FF, 0xFF8000FF, 0.)
        );
        assert_eq!(deck.slides[1].shapes.len(), 1);
    }

    #[test]
    fn a_table_is_a_grid_and_a_file_that_is_none_gives_nothing() {
        let pages = r##"<draw:page draw:master-page-name="Default">
            <draw:frame svg:x="0cm" svg:y="0cm" svg:width="10cm" svg:height="2cm"><table:table>
              <table:table-column table:style-name="co1" table:number-columns-repeated="2"/>
              <table:table-row table:style-name="ro1">
                <table:table-cell table:style-name="ce1" table:number-columns-spanned="2"><text:p>Head</text:p></table:table-cell>
                <table:covered-table-cell/></table:table-row>
              <table:table-row table:style-name="ro1"><table:table-cell><text:p>a</text:p></table:table-cell>
                <table:table-cell><text:p>b</text:p></table:table-cell></table:table-row>
            </table:table></draw:frame></draw:page>"##;
        let styles = r##"<style:style style:name="co1" style:family="table-column">
              <style:table-column-properties style:column-width="3cm"/></style:style>
            <style:style style:name="ro1" style:family="table-row">
              <style:table-row-properties style:row-height="1cm"/></style:style>
            <style:style style:name="ce1" style:family="table-cell">
              <style:graphic-properties draw:fill="solid" draw:fill-color="#004080"/>
              <style:table-cell-properties fo:border="0.03pt solid #808080"/>
              <style:text-properties fo:font-weight="bold"/></style:style>
            <text:list-style style:name="L1">"##;
        let content = content(pages).replace(r#"<text:list-style style:name="L1">"#, styles);
        let mut package = package(&[("content.xml", &content), ("styles.xml", STYLES)]);
        let deck_read = deck(&mut package).unwrap();
        let Inside::Table(table) = &deck_read.slides[0].shapes[1].inside else {
            panic!("no table");
        };
        assert!(close(table.columns[0], 141.73) && close(table.columns[1], 141.73));
        assert_eq!(table.line, Some(0x808080FF));
        let head = &table.rows[0];
        assert!(close(head.height, 28.35));
        assert_eq!((head.cells.len(), head.cells[0].span), (1, 2));
        assert_eq!(head.cells[0].fill, Some(0x004080FF));
        let run = &head.cells[0].text.paragraphs[0].runs[0];
        // White on the dark cell.
        assert_eq!(
            (run.text.as_str(), run.bold, run.colour),
            ("Head", true, WHITE)
        );
        assert_eq!(table.rows[1].cells.len(), 2);

        // A presentation with no pages is one still. A text document is
        // none, and neither is a file whose pages cannot be read.
        let mut empty = super::tests::package(&[("content.xml", &self::content(""))]);
        let read = deck(&mut empty).unwrap();
        assert!(read.slides.is_empty());
        assert_eq!(read.size, (793.7, 595.3));
        let text = "<office:document-content><office:body><office:text/></office:body></office:document-content>";
        assert!(deck(&mut super::tests::package(&[("content.xml", text)])).is_none());
        assert!(deck(&mut super::tests::package(&[("content.xml", "\u{1}\u{2}")])).is_none());
    }

    #[test]
    fn pages_are_found_a_few_at_a_time_and_read_in_any_order() {
        let pages: String = (0..STEP + 6)
            .map(|number| {
                format!(
                    r#"<draw:page draw:style-name="dp1" draw:master-page-name="Default">
                    <draw:frame draw:style-name="gr1" svg:x="0cm" svg:y="0cm" svg:width="14cm" svg:height="5cm">
                      <draw:image xlink:href="Pictures/p{}.png"/></draw:frame>
                    <draw:frame draw:style-name="gr1" svg:x="1cm" svg:y="6cm" svg:width="9cm" svg:height="2cm">
                      <draw:text-box><text:p>Page <text:page-number/> is {number}</text:p></draw:text-box>
                    </draw:frame></draw:page>"#,
                    number % 3
                )
            })
            .collect();
        let text = content(&pages);
        let parts = [("content.xml", text.as_str()), ("styles.xml", STYLES)];
        let in_turn = deck(&mut package(&parts)).unwrap();
        assert_eq!((in_turn.slides.len(), in_turn.cut), (STEP + 6, false));
        assert_eq!(in_turn.pictures.len(), 3);

        let blank = Slide {
            ground: Fill::Solid(WHITE),
            shapes: Vec::new(),
        };
        opened(&mut package(&parts), &mut |reader| {
            // The first page was found for the size of them all.
            assert_eq!(reader.find(), (STEP + 1, None));
            let mut read = Deck {
                size: reader.size(),
                ..Deck::default()
            };
            let mut same = |reader: &mut dyn Reader, index: usize| {
                let slide = reader.slide(index, &mut read);
                assert_eq!(
                    crate::slides::named(&slide, &read.pictures),
                    crate::slides::named(&in_turn.slides[index], &in_turn.pictures)
                );
            };
            for index in [STEP, 2, 0, 7, 2] {
                same(reader, index);
            }
            // A page that is not found yet is not there to read.
            assert_eq!(reader.slide(STEP + 3, &mut Deck::default()), blank);
            assert_eq!(reader.find(), (STEP + 6, Some(true)));
            assert_eq!(reader.find(), (STEP + 6, Some(true)));
            same(reader, STEP + 3);
        })
        .unwrap();

        // More pages than have a place: the rest are not looked for.
        let many = content(&"<draw:page/>".repeat(MOST_SLIDES + 3));
        opened(&mut package(&[("content.xml", &many)]), &mut |reader| {
            let found = loop {
                if let (found, Some(all)) = reader.find() {
                    break (found, all);
                }
            };
            assert_eq!(found, (MOST_SLIDES, false));
        })
        .unwrap();
    }
}
