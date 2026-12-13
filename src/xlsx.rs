//! An Excel workbook (xlsx, xlsm, and the templates xltx and xltm) read
//! into the sheets `sheet` describes: the cells with what they hold, their
//! number formats, fonts, fills and borders, the widths and heights, what
//! is merged and frozen, and the pictures laid on a sheet. Without GPUI.
//!
//! The file is a zip of XML parts. The styles, the theme and the list of
//! sheets are small and read as trees. A sheet and the texts the workbook
//! shares may be of any length, and are gone through a piece at a time.

use std::{
    collections::HashMap,
    fs::File,
    io::{BufReader, Read, Seek},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use crate::{
    markup::{Token, Tokens, attribute, decoded},
    numfmt::{self, Format, Locale},
    ooxml::{Package, decodable},
    sheet::{
        Across, Axis, BLACK, BOTTOM, Book, COLUMNS, Cell, Down, Edge, Font, INDEXED, LEFT, Line,
        MOST_CELLS, MOST_MERGED, MOST_PICTURES, MOST_SHEETS, OF_THE_CELL, Placed, RIGHT, ROWS, Row,
        Sheet, Style, TOP, Text, Value, WHITE, kept, mixed, pieces, place, range, tinted,
    },
    slides::{Element, family_here},
};

/// The most texts a workbook shares that are kept.
const MOST_TEXTS: usize = 3_000_000;

/// A name without what stands before its colon.
fn local(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, local)| local)
}

fn kid<'a, 'b>(element: &'b Element<'a>, name: &str) -> Option<&'b Element<'a>> {
    element.elements().find(|kid| local(kid.name) == name)
}

fn kids<'a, 'b>(element: &'b Element<'a>, name: &'b str) -> impl Iterator<Item = &'b Element<'a>> {
    element
        .elements()
        .filter(move |kid| local(kid.name) == name)
}

/// Whether a switch such as `<b/>` or `<b val="0"/>` is on.
fn switched(element: &Element, name: &str) -> bool {
    kid(element, name).is_some_and(|switch| switch.on("val").unwrap_or(true))
}

fn number<T: std::str::FromStr>(attributes: &str, name: &str) -> Option<T> {
    attribute(attributes, name)?.trim().parse().ok()
}

/// Whether a switch that is off unless it is written, such as `hidden="1"`,
/// is on.
fn set(attributes: &str, name: &str) -> bool {
    attribute(attributes, name).is_some_and(|value| !matches!(&*value, "0" | "false" | "off"))
}

/// The colours a workbook takes from its theme, in the order its cells
/// count them: the two lights and darks, the six accents and the links.
type Theme = [u32; 12];

const USUAL_THEME: Theme = [
    0xFFFFFF, 0x000000, 0xE7E6E6, 0x44546A, 0x4472C4, 0xED7D31, 0xA5A5A5, 0xFFC000, 0x5B9BD5,
    0x70AD47, 0x0563C1, 0x954F72,
];

fn theme(xml: &str) -> Theme {
    let tree = Element::parse(xml);
    let mut theme = USUAL_THEME;
    let Some(scheme) = tree.find("a:clrScheme") else {
        return theme;
    };
    for (place, name) in [
        "lt1", "dk1", "lt2", "dk2", "accent1", "accent2", "accent3", "accent4", "accent5",
        "accent6", "hlink", "folHlink",
    ]
    .into_iter()
    .enumerate()
    {
        let colour = kid(scheme, name)
            .and_then(|named| named.elements().next())
            .and_then(|colour| match local(colour.name) {
                "sysClr" => colour.get("lastClr"),
                _ => colour.get("val"),
            })
            .and_then(|hex| u32::from_str_radix(hex.trim(), 16).ok());
        if let Some(colour) = colour {
            theme[place] = colour & 0xff_ffff;
        }
    }
    theme
}

struct Palette {
    theme: Theme,
    indexed: Vec<u32>,
}

impl Palette {
    /// The colour an element such as `<color theme="4" tint="0.4"/>` names.
    /// `None` for the one a sheet chooses itself.
    fn of(&self, element: &Element) -> Option<u32> {
        let colour = if let Some(hex) = element.get("rgb") {
            u32::from_str_radix(hex.trim(), 16).ok()? & 0xff_ffff
        } else if let Some(place) = element.number::<usize>("theme") {
            *self.theme.get(place)?
        } else {
            *self.indexed.get(element.number::<usize>("indexed")?)?
        };
        let tint = element.number::<f32>("tint").unwrap_or(0.);
        Some(tinted(colour << 8 | 0xff, tint))
    }
}

fn font_of(element: &Element, palette: &Palette, from: &Font) -> Font {
    let size = kid(element, "sz")
        .and_then(|size| size.number::<f32>("val"))
        .filter(|size| (1. ..=409.).contains(size));
    let family = kid(element, "name")
        .or(kid(element, "rFont"))
        .and_then(|name| name.get("val"))
        .and_then(|name| family_here(&name));
    Font {
        family: family.or(from.family.clone()),
        size: size.unwrap_or(from.size),
        bold: switched(element, "b"),
        italic: switched(element, "i"),
        underline: kid(element, "u")
            .is_some_and(|line| line.get("val").is_none_or(|kind| kind != "none")),
        struck: switched(element, "strike"),
        colour: kid(element, "color")
            .and_then(|colour| palette.of(colour))
            .unwrap_or(BLACK),
    }
}

fn fill_of(element: &Element, palette: &Palette) -> Option<u32> {
    if let Some(blend) = kid(element, "gradientFill") {
        // A blend is drawn as the colour half way along it.
        let stops: Vec<u32> = kids(blend, "stop")
            .filter_map(|stop| palette.of(kid(stop, "color")?))
            .collect();
        return match stops.as_slice() {
            [] => None,
            [only] => Some(*only),
            [first, .., last] => Some(mixed(*first, *last, 0.5)),
        };
    }
    let pattern = kid(element, "patternFill")?;
    let front = kid(pattern, "fgColor").and_then(|colour| palette.of(colour));
    let back = kid(pattern, "bgColor").and_then(|colour| palette.of(colour));
    // How much of the cell the dots or the lines of a pattern cover.
    let share = match &*pattern.get("patternType")? {
        "none" => return None,
        "solid" => return front.or(back),
        "darkGray" => 0.75,
        "mediumGray" => 0.5,
        "lightGray" => 0.25,
        "gray125" => 0.125,
        "gray0625" => 0.0625,
        kind if kind.starts_with("dark") => 0.5,
        _ => 0.25,
    };
    Some(mixed(front.unwrap_or(BLACK), back.unwrap_or(WHITE), share))
}

fn edge_of(element: Option<&Element>, palette: &Palette) -> Edge {
    let Some(element) = element else {
        return Edge::default();
    };
    let line = match element.get("style").as_deref() {
        None | Some("none") => return Edge::default(),
        Some("hair") => Line::Hair,
        Some("medium") => Line::Medium,
        Some("thick") => Line::Thick,
        Some("double") => Line::Double,
        Some("dotted") => Line::Dotted,
        Some("dashed" | "dashDot" | "dashDotDot") => Line::Dashed,
        Some("mediumDashed" | "mediumDashDot" | "mediumDashDotDot" | "slantDashDot") => {
            Line::MediumDashed
        }
        Some(_) => Line::Thin,
    };
    Edge {
        line,
        colour: kid(element, "color")
            .and_then(|colour| palette.of(colour))
            .unwrap_or(BLACK),
    }
}

/// The styles of the cells, in the order the cells name them, with their
/// fonts and their formats in the lists of the workbook.
fn styles(xml: &str, palette: &mut Palette, locale: &Locale, book: &mut Book) {
    let tree = Element::parse(xml);
    let Some(sheet) = tree
        .elements()
        .find(|root| local(root.name) == "styleSheet")
    else {
        return;
    };
    if let Some(colours) = kid(sheet, "colors").and_then(|colours| kid(colours, "indexedColors")) {
        for (place, colour) in kids(colours, "rgbColor").enumerate().take(64) {
            if let Some(colour) = colour
                .get("rgb")
                .and_then(|hex| u32::from_str_radix(hex.trim(), 16).ok())
            {
                palette.indexed[place] = colour & 0xff_ffff;
            }
        }
    }
    let codes: HashMap<u32, String> = kid(sheet, "numFmts")
        .into_iter()
        .flat_map(|formats| kids(formats, "numFmt"))
        .filter_map(|format| {
            Some((
                format.number("numFmtId")?,
                format.get("formatCode")?.into_owned(),
            ))
        })
        .collect();
    let usual = Font::default();
    let fonts: Vec<Font> = kid(sheet, "fonts")
        .into_iter()
        .flat_map(|fonts| kids(fonts, "font"))
        .map(|font| font_of(font, palette, &usual))
        .collect();
    if !fonts.is_empty() {
        book.fonts = fonts;
    }
    let fills: Vec<Option<u32>> = kid(sheet, "fills")
        .into_iter()
        .flat_map(|fills| kids(fills, "fill"))
        .map(|fill| fill_of(fill, palette))
        .collect();
    let borders: Vec<[Edge; 4]> = kid(sheet, "borders")
        .into_iter()
        .flat_map(|borders| kids(borders, "border"))
        .map(|border| {
            let side = |name: &str, other: &str| {
                edge_of(kid(border, name).or(kid(border, other)), palette)
            };
            let mut edges = [Edge::default(); 4];
            edges[LEFT] = side("left", "start");
            edges[TOP] = side("top", "top");
            edges[RIGHT] = side("right", "end");
            edges[BOTTOM] = side("bottom", "bottom");
            edges
        })
        .collect();
    let mut formats: HashMap<u32, u32> = HashMap::new();
    let Some(cells) = kid(sheet, "cellXfs") else {
        return;
    };
    book.styles.clear();
    for cell in kids(cells, "xf") {
        let id = cell.number::<u32>("numFmtId").unwrap_or(0);
        let format = *formats.entry(id).or_insert_with(|| {
            let code = codes
                .get(&id)
                .cloned()
                .or_else(|| numfmt::builtin(id, locale))
                .unwrap_or_else(|| "General".into());
            book.formats.push(Format::read(&code));
            book.formats.len() as u32 - 1
        });
        let mut style = Style {
            font: cell.number("fontId").unwrap_or(0),
            format,
            fill: cell
                .number::<usize>("fillId")
                .and_then(|fill| *fills.get(fill)?),
            edges: cell
                .number::<usize>("borderId")
                .and_then(|border| borders.get(border).copied())
                .unwrap_or_default(),
            ..Style::default()
        };
        if let Some(alignment) = kid(cell, "alignment") {
            let justified = |name: &str| {
                matches!(
                    alignment.get(name).as_deref(),
                    Some("justify" | "distributed")
                )
            };
            style.across = match alignment.get("horizontal").as_deref() {
                Some("left" | "fill" | "justify") => Across::Left,
                Some("center" | "centerContinuous" | "distributed") => Across::Centre,
                Some("right") => Across::Right,
                _ => Across::General,
            };
            style.down = match alignment.get("vertical").as_deref() {
                Some("top" | "justify" | "distributed") => Down::Top,
                Some("center") => Down::Middle,
                _ => Down::Bottom,
            };
            style.wraps = alignment.on("wrapText").unwrap_or(false)
                || justified("horizontal")
                || justified("vertical");
            style.shrinks = alignment.on("shrinkToFit").unwrap_or(false);
            style.indent = alignment.number::<u32>("indent").unwrap_or(0).min(60) as u8;
        }
        book.styles.push(style);
    }
}

/// The texts a workbook shares between its cells, each with the fonts of
/// its parts.
fn shared_texts(part: impl Read, palette: &Palette, book: &mut Book, stop: &AtomicBool) {
    let usual = book.font(0).clone();
    let mut fonts: HashMap<String, u32> = HashMap::new();
    let mut text = String::new();
    let mut runs: Vec<(u32, u32)> = Vec::new();
    let mut taking = false;
    // How it is said aloud in Japanese, which is not what it says.
    let mut spoken = 0u32;
    let mut look: Option<String> = None;
    let mut font = OF_THE_CELL;
    pieces(part, |piece| {
        let mut tokens = Tokens::new(piece);
        while let Some(token) = tokens.next() {
            match token {
                Token::Open { name, closed, .. } => match local(name) {
                    "si" => {
                        text.clear();
                        runs.clear();
                        font = OF_THE_CELL;
                        if closed {
                            book.texts.push(Text::default());
                        }
                    }
                    "r" => font = OF_THE_CELL,
                    "rPr" if !closed => {
                        let inside = tokens.until_close(name);
                        look = Some(inside.to_string());
                    }
                    "rPh" if !closed => spoken += 1,
                    "t" if !closed && spoken == 0 => {
                        if let Some(look) = look.take() {
                            font = *fonts.entry(look).or_insert_with_key(|look| {
                                let tree = Element::parse(look);
                                book.font_like(font_of(&tree, palette, &usual))
                            });
                        }
                        if font != OF_THE_CELL || !runs.is_empty() {
                            runs.push((text.len() as u32, font));
                        }
                        taking = true;
                    }
                    _ => {}
                },
                Token::Close(name) => match local(name) {
                    "t" => taking = false,
                    "r" => look = None,
                    "rPh" => spoken = spoken.saturating_sub(1),
                    "si" => {
                        let all = kept(&text);
                        runs.retain(|(start, _)| (*start as usize) < all.len());
                        book.texts.push(Text {
                            text: all.into(),
                            runs: std::mem::take(&mut runs).into(),
                        });
                    }
                    _ => {}
                },
                Token::Text(piece) if taking => text.push_str(&decoded(piece)),
                Token::Raw(piece) if taking => text.push_str(piece),
                _ => {}
            }
        }
        book.texts.len() < MOST_TEXTS && !stop.load(Ordering::Relaxed)
    });
}

/// The widest figure of the font of a workbook, which its columns are
/// counted in.
fn figure_width(font: &Font) -> f32 {
    (font.size * 96. / 72. * 0.5).round().max(1.)
}

/// The width of a column as the file writes it, in pixels.
fn column_pixels(width: f32, figure: f32) -> f32 {
    (((256. * width + (128. / figure).trunc()) / 256.) * figure).trunc()
}

/// What a sheet says before its rows and after them, and its rows as they
/// are read.
struct Reading<'a> {
    sheet: Sheet,
    figure: f32,
    styles: &'a [bool],
    book: &'a Book,
    /// The height the open row is given, where the file gives it one.
    height: Option<f32>,
    /// How many cells may still be kept.
    room: &'a mut usize,
    row: Row,
    next_row: u32,
    next_column: u32,
    /// The kind and the style of the open cell.
    cell: Option<(String, u32)>,
    text: String,
    taking: bool,
    spoken: u32,
    /// The rows have all been gone through.
    done: bool,
    /// The last row the sheet says it has.
    said_rows: Option<u32>,
    /// The part that holds its pictures.
    drawing: Option<String>,
}

impl Reading<'_> {
    fn end_cell(&mut self) {
        let Some((kind, style)) = self.cell.take() else {
            return;
        };
        let written = self.text.trim();
        let value = match kind.as_str() {
            _ if written.is_empty() && kind != "inlineStr" && kind != "str" => Value::Blank,
            "s" => match written.parse::<usize>() {
                Ok(index) if index < self.book.texts.len() => Value::Shared(index as u32),
                _ => Value::Blank,
            },
            "b" => Value::Bool(written == "1" || written.eq_ignore_ascii_case("true")),
            "e" => Value::Error(written.into()),
            "inlineStr" | "str" => {
                if self.text.is_empty() {
                    Value::Blank
                } else {
                    Value::Text(kept(&self.text).into())
                }
            }
            "d" => Value::Figure(written.into()),
            _ => match written.parse::<f64>() {
                Ok(number) => Value::Number(number),
                Err(_) => Value::Text(kept(written).into()),
            },
        };
        let shows = self.styles.get(style as usize).copied().unwrap_or(false);
        if value == Value::Blank && !shows {
            return;
        }
        let column = self.next_column - 1;
        if self
            .row
            .cells
            .last()
            .is_none_or(|last| last.column < column)
        {
            self.row.cells.push(Cell {
                column,
                style,
                value,
            });
        }
    }

    fn end_row(&mut self) {
        self.end_cell();
        let row = std::mem::take(&mut self.row);
        // A row with no height of its own is as tall as its largest letters
        // ask, which Excel works out as it opens the file.
        let tall = self.height.take().or_else(|| {
            let most = row
                .cells
                .iter()
                .filter(|cell| cell.value != Value::Blank)
                .map(|cell| self.book.font(self.book.style(cell.style).font).size)
                .fold(0., f32::max);
            let tall = (most.min(400.) * 96. / 72. * 1.3).ceil();
            (most > self.book.font(0).size && tall > self.sheet.rows.size(row.index))
                .then_some(tall)
        });
        if let Some(tall) = tall {
            self.sheet.rows.set(row.index, row.index, tall);
        }
        if (row.cells.is_empty() && row.style.is_none()) || self.sheet.cut.is_some() {
            return;
        }
        if *self.room < row.cells.len() {
            *self.room = 0;
            self.sheet.cut = Some((row.index, self.said_rows));
            return;
        }
        *self.room -= row.cells.len();
        if self
            .sheet
            .filled
            .last()
            .is_none_or(|last| last.index < row.index)
        {
            self.sheet.filled.push(row);
        }
    }

    fn open(&mut self, name: &str, attributes: &str, closed: bool) {
        match name {
            "tabColor" => {
                let palette = attribute(attributes, "rgb")
                    .and_then(|hex| u32::from_str_radix(hex.trim(), 16).ok());
                self.sheet.tab = palette.map(|colour| colour << 8 | 0xff);
            }
            "dimension" => {
                self.said_rows = attribute(attributes, "ref")
                    .and_then(|reference| range(&reference))
                    .map(|[_, _, _, bottom]| bottom + 1);
            }
            "sheetView" => {
                self.sheet.lines = !attribute(attributes, "showGridLines")
                    .is_some_and(|shown| matches!(&*shown, "0" | "false"));
            }
            "pane" => {
                let frozen =
                    attribute(attributes, "state").is_some_and(|state| state.starts_with("frozen"));
                if frozen {
                    let split = |name: &str| {
                        number::<f64>(attributes, name).map_or(0, |split| split.max(0.) as u32)
                    };
                    self.sheet.frozen = (split("xSplit"), split("ySplit"));
                }
            }
            "sheetFormatPr" => {
                let width = match number::<f32>(attributes, "defaultColWidth") {
                    Some(width) => column_pixels(width, self.figure),
                    // The usual width is rounded up to eight pixels.
                    None => {
                        let figures = number::<f32>(attributes, "baseColWidth").unwrap_or(8.);
                        ((figures * self.figure + 5.) / 8.).ceil() * 8.
                    }
                };
                self.sheet.columns = Axis::new(width);
                if let Some(height) = number::<f32>(attributes, "defaultRowHeight") {
                    self.sheet.rows = Axis::new((height * 96. / 72.).round());
                }
            }
            "col" => {
                let (Some(first), Some(last)) = (
                    number::<u32>(attributes, "min"),
                    number::<u32>(attributes, "max"),
                ) else {
                    return;
                };
                let (first, last) = (first.max(1) - 1, last.clamp(1, COLUMNS) - 1);
                if set(attributes, "hidden") {
                    self.sheet.columns.set(first, last, 0.);
                } else if let Some(width) = number::<f32>(attributes, "width") {
                    self.sheet
                        .columns
                        .set(first, last, column_pixels(width, self.figure));
                }
                if let Some(style) = number::<u32>(attributes, "style").filter(|style| *style > 0) {
                    self.sheet.column_styles.push((first, last, style));
                }
            }
            "row" => {
                self.end_row();
                let index = number::<u32>(attributes, "r")
                    .map_or(self.next_row, |row| row.max(1) - 1)
                    .min(ROWS - 1);
                self.next_row = index + 1;
                self.next_column = 0;
                self.height = if set(attributes, "hidden") {
                    Some(0.)
                } else {
                    number::<f32>(attributes, "ht").map(|height| (height * 96. / 72.).round())
                };
                self.row = Row {
                    index,
                    style: number::<u32>(attributes, "s")
                        .filter(|style| *style > 0 && set(attributes, "customFormat")),
                    cells: Vec::new(),
                };
            }
            "c" => {
                self.end_cell();
                let column = attribute(attributes, "r")
                    .and_then(|reference| place(&reference))
                    .map_or(self.next_column, |(column, _)| column)
                    .min(COLUMNS - 1);
                self.next_column = column + 1;
                let kind = attribute(attributes, "t").unwrap_or_default().into_owned();
                self.cell = Some((kind, number(attributes, "s").unwrap_or(0)));
                self.text.clear();
                if closed {
                    self.end_cell();
                }
            }
            "v" | "t" if self.cell.is_some() && !closed && self.spoken == 0 => self.taking = true,
            "rPh" if !closed => self.spoken += 1,
            "mergeCell" => {
                if self.sheet.merged.len() < MOST_MERGED
                    && let Some(merge) =
                        attribute(attributes, "ref").and_then(|reference| range(&reference))
                    && (merge[0], merge[1]) != (merge[2], merge[3])
                {
                    self.sheet.merged.push(merge);
                }
            }
            "drawing" => {
                self.drawing = attribute(attributes, "r:id").map(|id| id.into_owned());
            }
            _ => {}
        }
    }

    fn close(&mut self, name: &str) {
        match name {
            "v" | "t" => self.taking = false,
            "rPh" => self.spoken = self.spoken.saturating_sub(1),
            "c" => self.end_cell(),
            "row" => self.end_row(),
            "sheetData" => {
                self.end_row();
                self.done = true;
            }
            _ => {}
        }
    }

    fn read(&mut self, piece: &str) {
        for token in Tokens::new(piece) {
            match token {
                Token::Open {
                    name,
                    attributes,
                    closed,
                } => self.open(local(name), attributes, closed),
                Token::Close(name) => self.close(local(name)),
                Token::Text(piece) if self.taking => self.text.push_str(&decoded(piece)),
                Token::Raw(piece) if self.taking => self.text.push_str(piece),
                _ => {}
            }
        }
    }
}

/// One sheet. `None` when told to stop.
fn sheet_of(
    part: impl Read,
    name: &str,
    book: &Book,
    shows: &[bool],
    room: &mut usize,
    stop: &AtomicBool,
) -> Option<(Sheet, Option<String>)> {
    let figure = figure_width(book.font(0));
    let mut reading = Reading {
        sheet: Sheet::new(
            name.to_string(),
            Axis::new(((8. * figure + 5.) / 8.).ceil() * 8.),
            Axis::new(20.),
        ),
        figure,
        styles: shows,
        book,
        height: None,
        room,
        row: Row::default(),
        next_row: 0,
        next_column: 0,
        cell: None,
        text: String::new(),
        taking: false,
        spoken: 0,
        done: false,
        said_rows: None,
        drawing: None,
    };
    pieces(part, |piece| {
        if reading.sheet.cut.is_some() && !reading.done {
            // Past the rows that are kept, all that is asked of a piece is
            // where the rows end: what is merged comes after them.
            if let Some(end) = piece.find("</sheetData>") {
                reading.done = true;
                reading.cell = None;
                reading.row = Row::default();
                reading.read(&piece[end..]);
            }
        } else {
            reading.read(piece);
        }
        !stop.load(Ordering::Relaxed)
    });
    if stop.load(Ordering::Relaxed) {
        return None;
    }
    reading.end_row();
    let Reading {
        mut sheet, drawing, ..
    } = reading;
    sheet.settle();
    Some((sheet, drawing))
}

/// The pictures a drawing lays on a sheet, each where its corners are.
fn pictures<R: Read + Seek>(
    package: &mut Package<R>,
    part: &str,
    sheet: &mut Sheet,
    book: &mut Book,
) {
    let Some((xml, _)) = package.text(part) else {
        return;
    };
    let relations = package.relations(part);
    let tree = Element::parse(&xml);
    let Some(drawing) = tree.elements().next() else {
        return;
    };
    // A length of Office in pixels: 914,400 of its units make an inch.
    let pixels = |units: f64| units / 9525.;
    let corner = |anchor: &Element, name: &str| {
        let corner = kid(anchor, name)?;
        let said = |name: &str| kid(corner, name).map(|value| value.text());
        let column: u32 = said("col")?.trim().parse().ok()?;
        let row: u32 = said("row")?.trim().parse().ok()?;
        let shift = |name: &str| {
            said(name)
                .and_then(|shift| shift.trim().parse::<f64>().ok())
                .map_or(0., pixels)
        };
        Some((
            sheet.columns.start(column.min(COLUMNS)) + shift("colOff"),
            sheet.rows.start(row.min(ROWS)) + shift("rowOff"),
        ))
    };
    let mut placed = Vec::new();
    for anchor in drawing.elements() {
        if placed.len() >= MOST_PICTURES {
            break;
        }
        let Some(picture) = kid(anchor, "pic") else {
            continue;
        };
        let Some(fill) = kid(picture, "blipFill") else {
            continue;
        };
        let file = kid(fill, "blip")
            .and_then(|blip| blip.get("r:embed"))
            .and_then(|id| relations.get(&*id));
        let Some(file) = file.filter(|file| decodable(file)) else {
            continue;
        };
        let size = |element: &Element| {
            Some((
                pixels(element.number::<f64>("cx")?),
                pixels(element.number::<f64>("cy")?),
            ))
        };
        let frame = match local(anchor.name) {
            "twoCellAnchor" => corner(anchor, "from")
                .zip(corner(anchor, "to"))
                .map(|((x, y), (right, bottom))| (x, y, right - x, bottom - y)),
            "oneCellAnchor" => corner(anchor, "from")
                .zip(kid(anchor, "ext").and_then(size))
                .map(|((x, y), (wide, tall))| (x, y, wide, tall)),
            "absoluteAnchor" => kid(anchor, "pos")
                .and_then(|at| {
                    Some((
                        pixels(at.number::<f64>("x")?),
                        pixels(at.number::<f64>("y")?),
                    ))
                })
                .zip(kid(anchor, "ext").and_then(size))
                .map(|((x, y), (wide, tall))| (x, y, wide, tall)),
            _ => None,
        };
        let Some((x, y, wide, tall)) = frame.filter(|frame| frame.2 >= 1. && frame.3 >= 1.) else {
            continue;
        };
        let mut crop = [0.; 4];
        if let Some(cut) = kid(fill, "srcRect") {
            for (side, name) in ["l", "t", "r", "b"].into_iter().enumerate() {
                crop[side] = cut.number::<f32>(name).unwrap_or(0.) / 100_000.;
            }
        }
        let share = wide as f32 / 1920.;
        let known = book
            .pictures
            .iter()
            .position(|known| known.part == *file && known.crop == crop);
        let index = match known {
            Some(index) => {
                book.pictures[index].share = book.pictures[index].share.max(share).min(1.);
                index
            }
            None => {
                book.pictures.push(crate::slides::PictureFile {
                    part: file.clone(),
                    crop,
                    share: share.clamp(0.02, 1.),
                });
                book.pictures.len() - 1
            }
        };
        placed.push(Placed {
            picture: index,
            x,
            y,
            wide: wide as f32,
            tall: tall as f32,
        });
    }
    sheet.pictures = placed;
}

fn workbook<R: Read + Seek>(
    package: &mut Package<R>,
    locale: &Locale,
    stop: &AtomicBool,
) -> Option<Book> {
    const BOOK: &str = "xl/workbook.xml";
    let (xml, _) = package.text(BOOK)?;
    let relations = package.relations(BOOK);
    let mut book = Book {
        fonts: vec![Font::default()],
        formats: vec![Format::default()],
        styles: vec![Style::default()],
        ..Book::default()
    };
    // The name and the part of each sheet that is on show, and which of
    // all the sheets the file was last on.
    let mut sheets = Vec::new();
    let mut active = 0;
    let mut listed = 0;
    for token in Tokens::new(&xml) {
        let Token::Open {
            name, attributes, ..
        } = token
        else {
            continue;
        };
        match local(name) {
            "workbookPr" => book.from_1904 = set(attributes, "date1904"),
            "workbookView" => active = number::<usize>(attributes, "activeTab").unwrap_or(0),
            "sheet" => {
                let hidden = attribute(attributes, "state").is_some_and(|state| state != "visible");
                let part = attribute(attributes, "r:id").and_then(|id| relations.get(&*id));
                if let (false, Some(part), Some(name)) =
                    (hidden, part, attribute(attributes, "name"))
                    && part.contains("worksheets/")
                {
                    if listed <= active {
                        book.on = sheets.len();
                    }
                    sheets.push((name.into_owned(), part.clone()));
                }
                listed += 1;
            }
            _ => {}
        }
    }
    if sheets.is_empty() {
        return None;
    }
    let part_of = |kind: &str, usual: &str| {
        relations
            .values()
            .find(|part| part.contains(kind))
            .cloned()
            .unwrap_or_else(|| usual.to_string())
    };
    let mut palette = Palette {
        theme: package
            .text(&part_of("theme/", "xl/theme/theme1.xml"))
            .map_or(USUAL_THEME, |(xml, _)| theme(&xml)),
        indexed: INDEXED.to_vec(),
    };
    // The colours of the system, which a cell asks for by these numbers.
    palette.indexed.extend([0x000000, 0xFFFFFF]);
    if let Some((xml, _)) = package.text(&part_of("styles", "xl/styles.xml")) {
        styles(&xml, &mut palette, locale, &mut book);
    }
    if let Some(part) = package.part(&part_of("sharedStrings", "xl/sharedStrings.xml")) {
        shared_texts(part, &palette, &mut book, stop);
    }
    if stop.load(Ordering::Relaxed) {
        return None;
    }
    let shows: Vec<bool> = book.styles.iter().map(Style::shows_when_empty).collect();
    let mut room = MOST_CELLS;
    book.more = sheets.len().saturating_sub(MOST_SHEETS);
    for (name, part) in sheets.iter().take(MOST_SHEETS) {
        if room == 0 {
            // Nothing of this one can be kept.
            let mut sheet = Sheet::new(name.clone(), Axis::new(64.), Axis::new(20.));
            sheet.cut = Some((0, None));
            book.sheets.push(sheet);
            continue;
        }
        let Some(xml) = package.part(part) else {
            continue;
        };
        let (mut sheet, drawing) = sheet_of(xml, name, &book, &shows, &mut room, stop)?;
        let drawing = drawing.and_then(|id| package.relations(part).remove(&id));
        if let Some(drawing) = drawing {
            pictures(package, &drawing, &mut sheet, &mut book);
        }
        book.sheets.push(sheet);
    }
    book.on = book.on.min(book.sheets.len().saturating_sub(1));
    (!book.sheets.is_empty()).then_some(book)
}

/// The workbook of a file whose name says it is one. `None` when the file
/// is not what its name says, or when told to stop.
pub fn read(path: &Path, stop: &AtomicBool) -> Option<Book> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(extension.as_str(), "xlsx" | "xlsm" | "xltx" | "xltm") {
        return None;
    }
    let file = BufReader::new(File::open(path).ok()?);
    workbook(&mut Package::open(file)?, Locale::here(), stop)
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
        Package::open(Cursor::new(zip.finish().unwrap().into_inner())).unwrap()
    }

    const BOOK: &str = r#"<workbook><workbookPr/><bookViews><workbookView activeTab="2"/></bookViews>
        <sheets><sheet name="Sums" sheetId="1" r:id="rId1"/>
        <sheet name="Away" sheetId="2" state="hidden" r:id="rId2"/>
        <sheet name="Notes" sheetId="3" r:id="rId3"/></sheets></workbook>"#;
    const RELATIONS: &str = r#"<Relationships>
        <Relationship Id="rId1" Target="worksheets/sheet1.xml"/>
        <Relationship Id="rId2" Target="worksheets/sheet2.xml"/>
        <Relationship Id="rId3" Target="worksheets/sheet3.xml"/>
        <Relationship Id="rId4" Target="styles.xml"/>
        <Relationship Id="rId5" Target="sharedStrings.xml"/>
        <Relationship Id="rId6" Target="theme/theme1.xml"/></Relationships>"#;
    const THEME: &str = r#"<a:theme><a:themeElements><a:clrScheme name="x">
        <a:dk1><a:sysClr val="windowText" lastClr="101010"/></a:dk1>
        <a:lt1><a:srgbClr val="FAFAFA"/></a:lt1>
        <a:dk2><a:srgbClr val="1F2A44"/></a:dk2><a:lt2><a:srgbClr val="EEEEEE"/></a:lt2>
        <a:accent1><a:srgbClr val="4472C4"/></a:accent1></a:clrScheme></a:themeElements></a:theme>"#;
    const STYLES: &str = r##"<styleSheet>
        <numFmts count="1"><numFmt numFmtId="164" formatCode="#,##0.00\ &quot;kr&quot;"/></numFmts>
        <fonts><font><sz val="11"/><color theme="1"/><name val="Calibri"/></font>
          <font><b/><i val="0"/><u/><strike/><sz val="14"/><color rgb="FFC00000"/><name val="Liberation Sans"/></font>
          <font><sz val="9"/><color theme="4" tint="0.3999"/><name val="Arial"/></font></fonts>
        <fills><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill>
          <fill><patternFill patternType="solid"><fgColor theme="4" tint="0.7999"/><bgColor indexed="64"/></patternFill></fill>
          <fill><patternFill patternType="solid"><fgColor indexed="10"/></patternFill></fill></fills>
        <borders><border><left/><right/><top/><bottom/></border>
          <border><left style="thin"><color auto="1"/></left><right style="medium"><color rgb="FF00FF00"/></right>
            <top style="double"><color theme="1"/></top><bottom style="dashed"><color indexed="12"/></bottom></border></borders>
        <cellXfs><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/>
          <xf numFmtId="164" fontId="1" fillId="2" borderId="1"><alignment horizontal="center" vertical="top" wrapText="1" indent="2"/></xf>
          <xf numFmtId="14" fontId="2" fillId="3" borderId="0"><alignment horizontal="right" shrinkToFit="1"/></xf>
          <xf numFmtId="10" fontId="0" fillId="0" borderId="0"/></cellXfs></styleSheet>"##;
    const SHARED: &str = r#"<sst><si><t>Plain</t></si>
        <si><r><t>Part </t></r><r><rPr><b/><sz val="12"/><color rgb="FFFF0000"/><rFont val="Arial"/></rPr><t>bold</t></r><rPh><t>no</t></rPh></si>
        <si><t xml:space="preserve"> a &amp; b </t></si></sst>"#;

    fn read_book(sheets: &[&str]) -> Book {
        let mut parts: Vec<(String, Vec<u8>)> = vec![
            ("xl/workbook.xml".into(), BOOK.into()),
            ("xl/_rels/workbook.xml.rels".into(), RELATIONS.into()),
            ("xl/theme/theme1.xml".into(), THEME.into()),
            ("xl/styles.xml".into(), STYLES.into()),
            ("xl/sharedStrings.xml".into(), SHARED.into()),
        ];
        for (index, sheet) in sheets.iter().enumerate() {
            parts.push((
                format!("xl/worksheets/sheet{}.xml", index + 1),
                sheet.as_bytes().to_vec(),
            ));
        }
        let parts: Vec<(&str, &[u8])> = parts
            .iter()
            .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
            .collect();
        workbook(
            &mut package(&parts),
            &Locale::english(),
            &AtomicBool::new(false),
        )
        .unwrap()
    }

    const SUMS: &str = r#"<worksheet><sheetPr><tabColor rgb="FF00B050"/></sheetPr><dimension ref="A1:D9"/>
        <sheetViews><sheetView showGridLines="0" workbookViewId="0"><pane xSplit="1" ySplit="2" topLeftCell="B3" state="frozen"/></sheetView></sheetViews>
        <sheetFormatPr defaultRowHeight="15"/>
        <cols><col min="1" max="1" width="20.7109375" customWidth="1"/><col min="3" max="4" width="9.140625" hidden="1"/>
          <col min="6" max="6" width="9.140625" style="2"/></cols>
        <sheetData><row r="1" ht="30" customHeight="1"><c r="A1" t="s"><v>0</v></c><c r="B1" s="1"><v>1234.5</v></c><c r="D1" t="s"><v>1</v></c></row>
          <row r="3" hidden="1"><c r="A3"><v>7</v></c></row>
          <row r="4" s="3" customFormat="1"><c r="A4" t="b"><v>1</v></c><c r="B4" t="e"><v>#DIV/0!</v></c><c r="C4" t="str"><f>A1&amp;"x"</f><v>Plainx</v></c>
            <c r="D4" t="inlineStr"><is><t>in line</t></is></c><c r="E4" s="1"/><c r="F4" s="0"/><c r="G4" s="2"><v>45000</v></c></row>
          <row r="9"><c r="B9" s="3"><v>0.256</v></c></row></sheetData>
        <mergeCells count="2"><mergeCell ref="A6:C7"/><mergeCell ref="E1:E1"/></mergeCells></worksheet>"#;

    #[test]
    fn a_sheet_is_its_cells_with_what_they_hold() {
        let book = read_book(&[SUMS, "<worksheet/>", "<worksheet><sheetData/></worksheet>"]);
        // The hidden sheet is left out, and the file was last on the third.
        let names: Vec<&str> = book.sheets.iter().map(|sheet| &*sheet.name).collect();
        assert_eq!((names, book.on), (vec!["Sums", "Notes"], 1));
        let sums = &book.sheets[0];
        assert_eq!(sums.tab, Some(0x00B0_50FF));
        assert!(!sums.lines && book.sheets[1].lines);
        assert_eq!(sums.frozen, (1, 2));
        assert_eq!(sums.used, (7, 9));
        assert_eq!(sums.merged, vec![[0, 5, 2, 6]]);
        let held: Vec<(u32, Vec<(u32, &Value)>)> = sums
            .filled
            .iter()
            .map(|row| {
                (
                    row.index,
                    row.cells
                        .iter()
                        .map(|cell| (cell.column, &cell.value))
                        .collect(),
                )
            })
            .collect();
        assert_eq!(
            held,
            vec![
                (
                    0,
                    vec![
                        (0, &Value::Shared(0)),
                        (1, &Value::Number(1234.5)),
                        (3, &Value::Shared(1))
                    ]
                ),
                (2, vec![(0, &Value::Number(7.))]),
                (
                    3,
                    vec![
                        (0, &Value::Bool(true)),
                        (1, &Value::Error("#DIV/0!".into())),
                        (2, &Value::Text("Plainx".into())),
                        (3, &Value::Text("in line".into())),
                        // An empty cell is kept for its fill and its lines,
                        // and one that shows nothing is not.
                        (4, &Value::Blank),
                        (6, &Value::Number(45000.)),
                    ]
                ),
                (8, vec![(1, &Value::Number(0.256))]),
            ]
        );
        assert_eq!(sums.filled[2].style, Some(3));
        assert_eq!(sums.column_style(5), Some(2));
    }

    #[test]
    fn widths_and_heights_are_those_of_the_file() {
        let book = read_book(&[SUMS, "", "<worksheet/>"]);
        let sums = &book.sheets[0];
        // A width of 20.71 in the file is 145 pixels, the usual one 64, and
        // a hidden one none.
        let widths: Vec<f32> = (0..5).map(|column| sums.columns.size(column)).collect();
        assert_eq!(widths, [145., 64., 0., 0., 64.]);
        let heights: Vec<f32> = (0..4).map(|row| sums.rows.size(row)).collect();
        assert_eq!(heights, [40., 20., 0., 20.]);
        assert_eq!(column_pixels(9.140625, 7.), 64.);
        assert_eq!(column_pixels(1., 7.), 7.);
        assert_eq!(figure_width(&Font::default()), 7.);
    }

    #[test]
    fn styles_come_with_their_fonts_fills_lines_and_formats() {
        let book = read_book(&[SUMS, "", "<worksheet/>"]);
        let locale = Locale::english();
        assert_eq!(book.styles.len(), 4);
        // The theme of the file: its first dark is not quite black.
        assert_eq!(book.font(0).colour, 0x1010_10FF);
        let loud = book.style(1);
        let font = book.font(loud.font);
        assert_eq!(font.family.as_deref(), Some("Arial"));
        assert!(font.bold && !font.italic && font.underline && font.struck);
        assert_eq!((font.size, font.colour), (14., 0xC000_00FF));
        assert_eq!(loud.fill, Some(tinted(0x4472_C4FF, 0.7999)));
        assert_eq!(
            loud.edges.map(|edge| (edge.line, edge.colour)),
            [
                (Line::Thin, BLACK),
                (Line::Double, 0x1010_10FF),
                (Line::Medium, 0x00FF_00FF),
                (Line::Dashed, 0x0000_FFFF),
            ]
        );
        assert_eq!((loud.across, loud.down), (Across::Centre, Down::Top));
        assert!(loud.wraps && loud.indent == 2 && !loud.shrinks);
        assert_eq!(
            book.format(loud.format).number(1234.5, false, &locale).text,
            "1,234.50 kr"
        );
        let dated = book.style(2);
        assert_eq!(book.font(dated.font).colour, tinted(0x4472_C4FF, 0.3999));
        assert_eq!(
            (dated.fill, dated.across),
            (Some(0xFF00_00FF), Across::Right)
        );
        assert!(dated.shrinks);
        assert_eq!(
            book.format(dated.format)
                .number(45000., false, &locale)
                .text,
            "3/15/2023"
        );
        assert_eq!(
            book.format(book.style(3).format)
                .number(0.256, false, &locale)
                .text,
            "25.60%"
        );
    }

    #[test]
    fn a_shared_text_keeps_the_fonts_of_its_parts() {
        let book = read_book(&[SUMS, "", "<worksheet/>"]);
        assert_eq!(&*book.texts[0].text, "Plain");
        assert!(book.texts[0].runs.is_empty());
        let rich = &book.texts[1];
        assert_eq!(&*rich.text, "Part bold");
        assert_eq!(rich.runs.len(), 1);
        let (start, font) = rich.runs[0];
        let font = book.font(font);
        assert_eq!(start, 5);
        assert!(font.bold && font.size == 12. && font.colour == 0xFF00_00FF);
        assert_eq!(&*book.texts[2].text, " a & b ");
        assert!(book.texts[2].runs.is_empty());
    }

    #[test]
    fn a_workbook_too_large_shows_its_first_rows() {
        let mut rows = String::from("<worksheet><dimension ref=\"A1:B9000\"/><sheetData>");
        for row in 1..=9000 {
            rows.push_str(&format!(
                "<row r=\"{row}\"><c r=\"A{row}\"><v>{row}</v></c><c r=\"B{row}\"><v>2</v></c></row>"
            ));
        }
        rows.push_str(
            "</sheetData><mergeCells><mergeCell ref=\"A1:B1\"/></mergeCells></worksheet>",
        );
        let mut room = 5000;
        let book = Book::default();
        let (sheet, _) = sheet_of(
            rows.as_bytes(),
            "Long",
            &book,
            &[],
            &mut room,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(sheet.filled.len(), 2500);
        assert_eq!(sheet.cut, Some((2500, Some(9000))));
        // What comes after the rows is still read.
        assert_eq!(sheet.merged, vec![[0, 0, 1, 0]]);
        assert_eq!(room, 0);
        // Told to stop, nothing comes back.
        let mut room = 5000;
        let stopped = AtomicBool::new(true);
        assert!(sheet_of(rows.as_bytes(), "Long", &book, &[], &mut room, &stopped).is_none());
    }

    #[test]
    fn pictures_lie_where_their_corners_are() {
        let sheet = r#"<worksheet><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData><drawing r:id="rId1"/></worksheet>"#;
        let drawing = r#"<xdr:wsDr>
            <xdr:twoCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>95250</xdr:colOff><xdr:row>2</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from>
              <xdr:to><xdr:col>3</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>7</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to>
              <xdr:pic><xdr:blipFill><a:blip r:embed="rId1"/><a:srcRect l="10000" b="50000"/></xdr:blipFill></xdr:pic></xdr:twoCellAnchor>
            <xdr:oneCellAnchor><xdr:from><xdr:col>0</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>10</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from>
              <xdr:ext cx="952500" cy="476250"/><xdr:pic><xdr:blipFill><a:blip r:embed="rId2"/></xdr:blipFill></xdr:pic></xdr:oneCellAnchor>
            <xdr:oneCellAnchor><xdr:from><xdr:col>0</xdr:col><xdr:row>0</xdr:row></xdr:from><xdr:ext cx="9525" cy="9525"/>
              <xdr:sp/></xdr:oneCellAnchor></xdr:wsDr>"#;
        let book_xml = r#"<workbook><sheets><sheet name="P" r:id="rId1"/></sheets></workbook>"#;
        let mut package = package(&[
            ("xl/workbook.xml", book_xml.as_bytes()),
            (
                "xl/_rels/workbook.xml.rels",
                br#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#,
            ),
            ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
            (
                "xl/worksheets/_rels/sheet1.xml.rels",
                br#"<Relationships><Relationship Id="rId1" Target="../drawings/drawing1.xml"/></Relationships>"#,
            ),
            ("xl/drawings/drawing1.xml", drawing.as_bytes()),
            (
                "xl/drawings/_rels/drawing1.xml.rels",
                br#"<Relationships><Relationship Id="rId1" Target="../media/image1.png"/><Relationship Id="rId2" Target="../media/image2.emf"/></Relationships>"#,
            ),
        ]);
        let book = workbook(&mut package, &Locale::english(), &AtomicBool::new(false)).unwrap();
        let sheet = &book.sheets[0];
        // The drawing Windows alone draws is left out.
        assert_eq!(sheet.pictures.len(), 1);
        let placed = &sheet.pictures[0];
        assert_eq!((placed.x, placed.y), (74., 40.));
        assert_eq!((placed.wide, placed.tall), (118., 100.));
        assert_eq!(book.pictures[0].part, "xl/media/image1.png");
        assert_eq!(book.pictures[0].crop, [0.1, 0., 0., 0.5]);
        assert_eq!(sheet.extent(), (74. + 118. + 16., 40. + 100. + 16.));
    }
}
