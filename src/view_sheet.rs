//! The sheets of a workbook, one at a time, with their tabs under them. A
//! sheet is white with the lines, the fonts and the colours the file gives
//! it, whatever the theme: only the letters of its columns, the numbers of
//! its rows, the bars it scrolls by and the tabs are Estiba's. Nothing but
//! the cells in view is drawn, so a sheet of a million rows scrolls like
//! one of ten. Nothing but the rows in view and a little more is read
//! either: the view says which rows it shows, and draws what is there of
//! them. A row that is not read yet is empty, with its number fainter.

use std::{
    collections::HashMap,
    ops::Range,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use gpui::{
    AnyElement, App, AppContext as _, Bounds, ClickEvent, ContentMask, Context, Corners,
    DispatchPhase, Font, FontFeatures, FontStyle, FontWeight, Hitbox, HitboxBehavior, Hsla,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, RenderImage, ScrollDelta, ScrollEvent, ShapedLine, SharedString,
    StatefulInteractiveElement, StrikethroughStyle, Styled, TextAlign, TextRun, UnderlineStyle,
    Window, WrappedLine, canvas, div, fill, point, prelude::FluentBuilder, px, rgba, size,
};
use smallvec::SmallVec;

use crate::{
    app::Estiba,
    files::Entry,
    lang::tn,
    numfmt::{self, GENERAL_WIDTH, Locale},
    preview::DocState,
    sheet::{
        self, Across, BOTTOM, Book, COLUMNS, Down, Edge, GRID, LEFT, Line, OF_THE_CELL, RIGHT,
        ROWS, Sheet, Show, Style, TOP, Value, WHITE, letters,
    },
    slides,
    theme::*,
    ui::clipped,
    view_preview::Around,
};

/// How tall the letters of the columns are, with text at 100 %.
const HEAD_H: f32 = 20.;
/// How thick the bars the sheet scrolls by are, and the least their thumbs
/// are long.
const BAR: f32 = 10.;
const THUMB: f32 = 28.;
/// The room between the side of a cell and what it says.
const PAD: f32 = 3.;
/// How far a turn of the wheel or a press of a key moves the sheet: three
/// rows down, one column across.
const STEP_DOWN: f64 = 60.;
const STEP_ACROSS: f64 = 64.;
/// The line that parts what is frozen from what scrolls.
const FROZEN_LINE: u32 = 0x9E9E_9EFF;

/// A stretch of the view along one side of it: what is frozen, or what
/// scrolls. `from` and `to` are in pixels of the window from the corner of
/// the view, and `at` is the place on the sheet that `from` shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub from: f32,
    pub to: f32,
    pub at: f64,
    /// The first and the last column or row it may show.
    pub first: u32,
    pub last: u32,
}

/// Where everything of a sheet is in the room it has.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub room: (f32, f32),
    pub zoom: f32,
    /// How wide the numbers of the rows are and how tall the letters of the
    /// columns.
    pub head: (f32, f32),
    /// The columns and rows kept in view, and the room they take on the
    /// sheet.
    pub frozen: (u32, u32),
    pub still: (f64, f64),
    /// How far the sheet is scrolled, and the furthest it can be.
    pub scrolled: (f64, f64),
    pub most: (f64, f64),
}

impl Frame {
    pub fn of(sheet: &Sheet, room: (f32, f32), zoom: f32, scrolled: (f64, f64)) -> Frame {
        let zoom = zoom.clamp(0.25, 8.);
        let extent = sheet.extent();
        let head_h = (HEAD_H * zoom).round();
        let tall = f64::from((room.1 - head_h).max(0.) / zoom);
        // As wide as the longest number the view can reach.
        let last = sheet.rows.at(extent.1.max(tall)).saturating_add(1);
        let digits = last.to_string().len().max(2) as f32;
        let head_w = ((digits * 7. + 14.) * zoom).round();
        let wide = f64::from((room.0 - head_w).max(0.) / zoom);
        // What is frozen stays only while it leaves room for the rest.
        let mut frozen = sheet.frozen;
        let mut still = (sheet.columns.start(frozen.0), sheet.rows.start(frozen.1));
        if still.0 > wide * 0.6 {
            (frozen.0, still.0) = (0, 0.);
        }
        if still.1 > tall * 0.6 {
            (frozen.1, still.1) = (0, 0.);
        }
        let most = ((extent.0 - wide).max(0.), (extent.1 - tall).max(0.));
        Frame {
            room,
            zoom,
            head: (head_w, head_h),
            frozen,
            still,
            scrolled: (scrolled.0.clamp(0., most.0), scrolled.1.clamp(0., most.1)),
            most,
        }
    }

    /// The stretches of the view across, or down: the frozen one, when
    /// there is one, then the one that scrolls.
    pub fn bands(&self, down: bool) -> SmallVec<[Band; 2]> {
        let (head, room, frozen, still, scrolled, end) = if down {
            (
                self.head.1,
                self.room.1,
                self.frozen.1,
                self.still.1,
                self.scrolled.1,
                ROWS - 1,
            )
        } else {
            (
                self.head.0,
                self.room.0,
                self.frozen.0,
                self.still.0,
                self.scrolled.0,
                COLUMNS - 1,
            )
        };
        let mut bands = SmallVec::new();
        let edge = head + (still * f64::from(self.zoom)) as f32;
        if frozen > 0 {
            bands.push(Band {
                from: head,
                to: edge.min(room),
                at: 0.,
                first: 0,
                last: frozen - 1,
            });
        }
        if room > edge {
            bands.push(Band {
                from: edge,
                to: room,
                at: still + scrolled,
                first: frozen,
                last: end,
            });
        }
        bands
    }

    /// The track of the bar across or down, and the thumb on it: where
    /// each starts and how long it is. `None` when all of the sheet is in
    /// view that way.
    pub fn bar(&self, down: bool) -> Option<[f32; 4]> {
        let (most, scrolled, head, still, room) = if down {
            (
                self.most.1,
                self.scrolled.1,
                self.head.1,
                self.still.1,
                self.room.1,
            )
        } else {
            (
                self.most.0,
                self.scrolled.0,
                self.head.0,
                self.still.0,
                self.room.0,
            )
        };
        if most <= 0. {
            return None;
        }
        let from = head + (still * f64::from(self.zoom)) as f32;
        let track = room - BAR - from;
        if track < THUMB {
            return None;
        }
        let view = f64::from(track / self.zoom);
        let thumb = ((f64::from(track) * view / (view + most)) as f32).clamp(THUMB, track);
        let at = from + ((f64::from(track - thumb)) * scrolled / most) as f32;
        Some([from, track, at, thumb])
    }

    /// How far the sheet is scrolled when the thumb of a bar starts at
    /// `at`.
    pub fn scrolled_to(&self, down: bool, at: f32) -> f64 {
        let Some([from, track, _, thumb]) = self.bar(down) else {
            return 0.;
        };
        let most = if down { self.most.1 } else { self.most.0 };
        if track <= thumb {
            return 0.;
        }
        (f64::from(at - from) / f64::from(track - thumb)).clamp(0., 1.) * most
    }
}

/// A column or a row in view: which, and from where to where in the window.
#[derive(Clone, Copy)]
struct Span {
    index: u32,
    from: f32,
    to: f32,
}

/// What a cell says, shaped and placed.
enum Words {
    Line(Box<ShapedLine>),
    Wrapped(SmallVec<[WrappedLine; 1]>, TextAlign, Pixels),
}

struct Said {
    clip: Bounds<Pixels>,
    at: gpui::Point<Pixels>,
    line: Pixels,
    words: Words,
}

/// What one stretch of the view draws, gathered before any of it is drawn
/// so that each kind goes over the ones before it.
#[derive(Default)]
struct Drawn {
    covers: Vec<Bounds<Pixels>>,
    fills: Vec<(Bounds<Pixels>, Hsla)>,
    lines: Vec<(Bounds<Pixels>, Hsla)>,
    said: Vec<Said>,
}

fn colour(colour: u32) -> Hsla {
    rgba(colour).into()
}

/// The room between two places of the window.
fn area(left: f32, top: f32, right: f32, bottom: f32) -> Bounds<Pixels> {
    Bounds {
        origin: point(px(left), px(top)),
        size: size(px((right - left).max(0.)), px((bottom - top).max(0.))),
    }
}

/// All that a draw of a sheet needs, taken from the state before it.
struct Scene {
    book: Arc<Mutex<Book>>,
    on: usize,
    scrolled: (f64, f64),
    zoom: f32,
    pictures: Vec<(usize, Arc<RenderImage>)>,
    /// The bar the pointer holds.
    held: Option<bool>,
}

struct Painter<'a> {
    book: &'a Book,
    sheet: &'a Sheet,
    frame: &'a Frame,
    locale: &'a Locale,
    origin: gpui::Point<Pixels>,
    /// How many pixels of the screen one of the window is, and how thick
    /// the thinnest line is in pixels of the window.
    scale: f32,
    hair: f32,
    fonts: HashMap<u32, Font>,
}

impl Painter<'_> {
    fn snap(&self, place: f32) -> f32 {
        (place * self.scale).round() / self.scale
    }

    /// Where a place along the sheet is in the window.
    fn place(&self, band: &Band, at: f64, down: bool) -> f32 {
        let origin = if down { self.origin.y } else { self.origin.x };
        let off = ((at - band.at) * f64::from(self.frame.zoom)).clamp(-1e6, 1e6) as f32;
        self.snap(f32::from(origin) + band.from + off)
    }

    /// The columns or the rows a band shows.
    fn spans(&self, band: &Band, down: bool) -> Vec<Span> {
        let axis = if down {
            &self.sheet.rows
        } else {
            &self.sheet.columns
        };
        let mut spans = Vec::new();
        let end = band.at + f64::from((band.to - band.from) / self.frame.zoom);
        let mut index = axis.at(band.at).max(band.first);
        while index <= band.last && spans.len() < 2000 {
            let start = axis.start(index);
            if start >= end {
                break;
            }
            let extent = axis.size(index);
            if extent > 0. {
                spans.push(Span {
                    index,
                    from: self.place(band, start, down),
                    to: self.place(band, start + f64::from(extent), down),
                });
            }
            index += 1;
        }
        spans
    }

    fn font(&mut self, index: u32) -> Font {
        let book = self.book;
        self.fonts
            .entry(index)
            .or_insert_with(|| {
                let font = book.font(index);
                Font {
                    family: match &font.family {
                        Some(family) => SharedString::new(&**family),
                        None => UI_FONT.into(),
                    },
                    features: FontFeatures::default(),
                    fallbacks: None,
                    weight: if font.bold {
                        FontWeight::BOLD
                    } else {
                        FontWeight::NORMAL
                    },
                    style: if font.italic {
                        FontStyle::Italic
                    } else {
                        FontStyle::Normal
                    },
                }
            })
            .clone()
    }

    /// One part of a text in a font of the workbook.
    fn run(&mut self, length: usize, font: u32, tint: Option<u32>, size: f32) -> TextRun {
        let look = self.book.font(font);
        let thickness = px((size / 14.).max(1.));
        TextRun {
            len: length,
            font: self.font(font),
            color: colour(tint.unwrap_or(look.colour)),
            background_color: None,
            underline: look.underline.then_some(UnderlineStyle {
                thickness,
                color: None,
                wavy: false,
            }),
            strikethrough: look.struck.then_some(StrikethroughStyle {
                thickness,
                color: None,
            }),
        }
    }

    /// The lines of the four sides of a cell, or those of them that are
    /// asked for.
    fn edges(
        &self,
        edges: &[Edge; 4],
        sides: [bool; 4],
        [left, top, right, bottom]: [f32; 4],
        drawn: &mut Drawn,
    ) {
        let hair = self.hair;
        for side in [TOP, LEFT, BOTTOM, RIGHT] {
            let edge = edges[side];
            if edge.line == Line::None || !sides[side] {
                continue;
            }
            let thick = ((edge.line.weight() * self.frame.zoom * self.scale)
                .round()
                .max(1.))
                / self.scale;
            // The middle of the line between this cell and the next.
            let middle = match side {
                LEFT => left - hair / 2.,
                RIGHT => right - hair / 2.,
                TOP => top - hair / 2.,
                _ => bottom - hair / 2.,
            };
            let across = side == TOP || side == BOTTOM;
            let (start, end) = if across {
                (left - hair, right)
            } else {
                (top - hair, bottom)
            };
            let tint = colour(edge.colour);
            let mut stroke = |middle: f32, thick: f32, start: f32, end: f32| {
                let near = self.snap(middle - thick / 2.);
                let bounds = if across {
                    area(start, near, end, near + thick)
                } else {
                    area(near, start, near + thick, end)
                };
                drawn.lines.push((bounds, tint));
            };
            match edge.line {
                Line::Double => {
                    let one = thick / 3.;
                    stroke(middle - one, one.max(hair), start, end);
                    stroke(middle + one, one.max(hair), start, end);
                }
                Line::Dotted | Line::Dashed | Line::MediumDashed | Line::Hair => {
                    let (on, off) = match edge.line {
                        Line::Dashed | Line::MediumDashed => (thick * 4., thick * 2.),
                        Line::Dotted => (thick * 2., thick * 2.),
                        _ => (thick, thick),
                    };
                    let mut at = start;
                    while at < end {
                        stroke(middle, thick, at, (at + on).min(end));
                        at += on + off;
                    }
                }
                _ => stroke(middle, thick, start, end),
            }
        }
    }

    /// What a cell says, as the text and the fonts of its parts, with the
    /// side it stands at and whether it may run over its neighbours.
    #[allow(clippy::type_complexity)]
    fn text_of(
        &mut self,
        value: &Value,
        style: &Style,
        size: f32,
    ) -> Option<(String, Vec<TextRun>, Across, Option<usize>, Option<f64>)> {
        let format = self.book.format(style.format);
        let mut general = None;
        let (shown, runs, natural): (numfmt::Shown, Option<&[(u32, u32)]>, Across) = match value {
            Value::Blank => return None,
            Value::Number(number) => {
                if format.is_general() {
                    general = Some(*number);
                }
                let side = if format.is_text() {
                    Across::Left
                } else {
                    Across::Right
                };
                (
                    format.number(*number, self.book.from_1904, self.locale),
                    None,
                    side,
                )
            }
            Value::Shared(index) => {
                let text = self.book.texts.get(*index as usize)?;
                let shown = format.text(&text.text);
                let runs =
                    (*shown.text == *text.text && !text.runs.is_empty()).then_some(&*text.runs);
                (shown, runs, Across::Left)
            }
            Value::Text(text) => (format.text(text), None, Across::Left),
            Value::Figure(text) => (
                numfmt::Shown {
                    text: text.to_string(),
                    ..Default::default()
                },
                None,
                Across::Right,
            ),
            Value::Bool(true) => (
                numfmt::Shown {
                    text: "TRUE".into(),
                    ..Default::default()
                },
                None,
                Across::Centre,
            ),
            Value::Bool(false) => (
                numfmt::Shown {
                    text: "FALSE".into(),
                    ..Default::default()
                },
                None,
                Across::Centre,
            ),
            Value::Error(text) => (
                numfmt::Shown {
                    text: text.to_string(),
                    ..Default::default()
                },
                None,
                Across::Centre,
            ),
        };
        if shown.text.is_empty() {
            return None;
        }
        let mut text = shown.text;
        // A tab or the like has no width of its own in a line.
        if text.contains(|letter: char| letter.is_control() && letter != '\n') {
            text = text
                .chars()
                .map(|letter| {
                    if letter.is_control() && letter != '\n' {
                        ' '
                    } else {
                        letter
                    }
                })
                .collect();
        }
        let mut parts = Vec::new();
        match runs {
            Some(runs) => {
                let mut at = 0;
                for (place, (start, font)) in runs.iter().enumerate() {
                    let start = (*start as usize).min(text.len());
                    if start > at {
                        parts.push(self.run(start - at, style.font, None, size));
                        at = start;
                    }
                    let end = runs
                        .get(place + 1)
                        .map_or(text.len(), |(next, _)| (*next as usize).min(text.len()));
                    if end > at {
                        let font = if *font == OF_THE_CELL {
                            style.font
                        } else {
                            *font
                        };
                        parts.push(self.run(end - at, font, None, size));
                        at = end;
                    }
                }
                if at < text.len() {
                    parts.push(self.run(text.len() - at, style.font, None, size));
                }
            }
            None => parts.push(self.run(text.len(), style.font, shown.colour, size)),
        }
        let side = match style.across {
            Across::General => natural,
            side => side,
        };
        Some((text, parts, side, shown.fill, general))
    }

    /// Shapes what a cell says and puts it where it stands. `cell` is the
    /// room of the cell in the window and `run` how far its text may go on
    /// either side over cells that hold nothing.
    #[allow(clippy::too_many_arguments)]
    fn say(
        &mut self,
        value: &Value,
        style: &Style,
        cell: [f32; 4],
        run: Range<f32>,
        boundaries: &[f32],
        window: &mut Window,
        drawn: &mut Drawn,
    ) {
        let zoom = self.frame.zoom;
        let look = self.book.font(style.font);
        let mut size = (look.size * 96. / 72. * zoom).max(1.);
        let Some((text, mut runs, side, fill, general)) = self.text_of(value, style, size) else {
            return;
        };
        let [left, top, right, bottom] = cell;
        let (right, bottom) = (right - self.hair, bottom - self.hair);
        let pad = (PAD * zoom).round();
        let indent = f32::from(style.indent) * size * 0.62;
        let room = (right - left - 2. * pad - indent).max(1.);
        let within = area(left, top, right, bottom);
        let text_system = window.text_system().clone();
        if style.wraps {
            let mut pitch = (size * 1.3).round();
            let Ok(lines) =
                text_system.shape_text(text.into(), px(size), &runs, Some(px(room)), None)
            else {
                return;
            };
            let count: usize = lines
                .iter()
                .map(|line| line.wrap_boundaries.len() + 1)
                .sum();
            // Lines that are a little too many for the cell stand closer, as
            // close as the letters allow.
            let high = bottom - top - 2.;
            if pitch * count as f32 > high {
                pitch = (high / count as f32)
                    .floor()
                    .clamp((size * 1.15).ceil().min(pitch), pitch);
            }
            let tall = pitch * count as f32;
            let y = match style.down {
                Down::Top => top + 1.,
                Down::Middle => top + (bottom - top - tall) / 2.,
                Down::Bottom => bottom - tall - 1.,
            };
            let (align, x) = match side {
                Across::Right => (TextAlign::Right, left + pad),
                Across::Centre => (TextAlign::Center, left + pad + indent / 2.),
                _ => (TextAlign::Left, left + pad + indent),
            };
            drawn.said.push(Said {
                clip: within,
                // Text above the top of its cell starts there instead.
                at: point(px(x), px(self.snap(y.max(top)))),
                line: px(pitch),
                words: Words::Wrapped(lines, align, px(room)),
            });
            return;
        }
        let text = if text.contains('\n') {
            text.replace('\n', " ")
        } else {
            text
        };
        let shape = |text: &str, size: f32, runs: &[TextRun]| {
            text_system.shape_line(SharedString::new(text), px(size), runs, None)
        };
        let recoloured = |runs: &[TextRun], length: usize| {
            let mut run = runs[0].clone();
            run.len = length;
            vec![run]
        };
        let mut line = shape(&text, size, &runs);
        let mut text = text;
        if f32::from(line.width) > room
            && let Some(number) = general
        {
            // A number with no format of its own gives up figures to fit,
            // as a sheet has it.
            let each = f32::from(line.width) / text.chars().count().max(1) as f32;
            let mut most = ((room / each).floor() as usize).min(GENERAL_WIDTH);
            while let Some(narrower) = numfmt::general(number, most, self.locale) {
                let runs_now = recoloured(&runs, narrower.len());
                let shaped = shape(&narrower, size, &runs_now);
                let fits = f32::from(shaped.width) <= room;
                (text, line, runs) = (narrower, shaped, runs_now);
                if fits || most <= 1 {
                    break;
                }
                most -= 1;
            }
        }
        if style.shrinks && f32::from(line.width) > room {
            size = (size * room / f32::from(line.width)).max(4. * zoom);
            line = shape(&text, size, &runs);
        }
        let wide = f32::from(line.width);
        let tall = f32::from(line.ascent + line.descent).ceil();
        let y = match style.down {
            Down::Top => top + 1.,
            Down::Middle => top + (bottom - top - tall) / 2.,
            Down::Bottom => bottom - tall - (1. * zoom).round(),
        };
        let y = self.snap(y);
        // What fills the cell between two parts: money at one end and its
        // sign at the other.
        if let Some(split) = fill.filter(|split| wide <= room && text.is_char_boundary(*split)) {
            let (before, after) = text.split_at(split);
            let mut places = [(before, left + pad, false), (after, right - pad, true)];
            for (part, at, ends) in &mut places {
                if part.is_empty() {
                    continue;
                }
                let shaped = shape(part, size, &recoloured(&runs, part.len()));
                let x = if *ends {
                    *at - f32::from(shaped.width)
                } else {
                    *at
                };
                drawn.said.push(Said {
                    clip: within,
                    at: point(px(self.snap(x)), px(y)),
                    line: px(tall),
                    words: Words::Line(Box::new(shaped)),
                });
            }
            return;
        }
        let fits = wide <= room;
        // What does not fit runs over the cells beside it that hold
        // nothing, and is cut where one holds something. A number that is
        // cut keeps its start.
        let (clip_left, clip_right) = if fits {
            (left, right)
        } else {
            match side {
                Across::Right => (run.start.min(left), right),
                Across::Centre => (run.start.min(left), run.end.max(right)),
                _ => (left, run.end.max(right)),
            }
        };
        let x = match side {
            Across::Right => {
                let x = right - pad - indent - wide;
                if x < clip_left + pad && !matches!(value, Value::Shared(_) | Value::Text(_)) {
                    clip_left + pad
                } else {
                    x
                }
            }
            Across::Centre => (left + right) / 2. - wide / 2.,
            _ => left + pad + indent,
        };
        if !fits {
            // The lines between the cells it runs over are not drawn.
            let reach = (x.max(clip_left), (x + wide).min(clip_right));
            for boundary in boundaries {
                let inside = *boundary - self.hair > reach.0 && *boundary < reach.1;
                let own = (*boundary - right - self.hair).abs() < 0.01 && reach.1 <= right + pad;
                if inside && !own {
                    drawn
                        .covers
                        .push(area(*boundary - self.hair, top, *boundary, bottom));
                }
            }
        }
        drawn.said.push(Said {
            clip: area(clip_left, top, clip_right, bottom),
            at: point(px(self.snap(x)), px(y)),
            line: px(tall),
            words: Words::Line(Box::new(line)),
        });
    }

    /// Gathers what one stretch across and one down show between them.
    fn gather(&mut self, across: &Band, down: &Band, window: &mut Window) -> Drawn {
        let sheet = self.sheet;
        let book = self.book;
        let mut drawn = Drawn::default();
        let columns = self.spans(across, false);
        let rows = self.spans(down, true);
        let (Some(first_column), Some(last_column), Some(first_row), Some(last_row)) =
            (columns.first(), columns.last(), rows.first(), rows.last())
        else {
            return drawn;
        };
        let boundaries: Vec<f32> = columns.iter().map(|column| column.to).collect();
        let merged: Vec<[u32; 4]> = sheet
            .merged
            .iter()
            .filter(|merge| {
                merge[0] <= last_column.index
                    && merge[2] >= first_column.index
                    && merge[1] <= last_row.index
                    && merge[3] >= first_row.index
            })
            .copied()
            .collect();
        let merge_at = |column: u32, row: u32| {
            merged.iter().find(|merge| {
                (merge[0]..=merge[2]).contains(&column) && (merge[1]..=merge[3]).contains(&row)
            })
        };
        let column_x =
            |painter: &Self, column: u32| painter.place(across, sheet.columns.start(column), false);
        let hair = self.hair;
        // A fill takes the lines around its cell with it.
        let filled =
            |[left, top, right, bottom]: [f32; 4]| area(left - hair, top - hair, right, bottom);
        for row in &rows {
            let held = sheet.row(row.index);
            let row_style = held.and_then(|held| held.style);
            for column in &columns {
                let cell = held.and_then(|held| held.cell(column.index));
                let style = cell
                    .map(|cell| cell.style)
                    .or(row_style)
                    .or_else(|| sheet.column_style(column.index));
                let Some(style) = style.map(|style| book.style(style)) else {
                    continue;
                };
                let room = [column.from, row.from, column.to, row.to];
                if let Some(merge) = merge_at(column.index, row.index) {
                    // Of a cell that is part of a larger one, only the
                    // lines at the sides of the larger one show.
                    let sides = [
                        column.index == merge[0],
                        row.index == merge[1],
                        column.index == merge[2],
                        row.index == merge[3],
                    ];
                    self.edges(&style.edges, sides, room, &mut drawn);
                    continue;
                }
                if let Some(fill) = style.fill {
                    drawn.fills.push((filled(room), colour(fill)));
                }
                self.edges(&style.edges, [true; 4], room, &mut drawn);
                let Some(cell) = cell.filter(|cell| cell.value != Value::Blank) else {
                    continue;
                };
                let run = self.run_of(held, column.index, row.index, &merged, across);
                self.say(
                    &cell.value,
                    style,
                    room,
                    run,
                    &boundaries,
                    window,
                    &mut drawn,
                );
            }
            // What the cells out of view on either side say may run into
            // view.
            let Some(held) = held else {
                continue;
            };
            let said = |cell: &&sheet::Cell| cell.value != Value::Blank;
            let before = held
                .cells
                .partition_point(|cell| cell.column < first_column.index);
            let after = held
                .cells
                .partition_point(|cell| cell.column <= last_column.index);
            let outside = [
                held.cells[..before].iter().rev().take(64).find(said),
                held.cells[after..].iter().take(64).find(said),
            ];
            for cell in outside.into_iter().flatten() {
                let style = book.style(cell.style);
                let numbers = matches!(cell.value, Value::Number(_) | Value::Figure(_));
                if style.wraps
                    || numbers
                    || sheet.columns.size(cell.column) == 0.
                    || cell.column < across.first
                    || cell.column > across.last
                    || merge_at(cell.column, row.index).is_some()
                {
                    continue;
                }
                let left = column_x(self, cell.column);
                let right = column_x(self, cell.column + 1);
                let run = self.run_of(Some(held), cell.column, row.index, &merged, across);
                self.say(
                    &cell.value,
                    style,
                    [left, row.from, right, row.to],
                    run,
                    &boundaries,
                    window,
                    &mut drawn,
                );
            }
        }
        for merge in &merged {
            let room = [
                column_x(self, merge[0].max(across.first)),
                self.place(down, sheet.rows.start(merge[1].max(down.first)), true),
                column_x(self, (merge[2] + 1).min(across.last.saturating_add(1))),
                self.place(
                    down,
                    sheet
                        .rows
                        .start((merge[3] + 1).min(down.last.saturating_add(1))),
                    true,
                ),
            ];
            let held = sheet.row(merge[1]);
            let cell = held.and_then(|held| held.cell(merge[0]));
            let style = cell
                .map(|cell| cell.style)
                .or(held.and_then(|held| held.style))
                .or_else(|| sheet.column_style(merge[0]))
                .map(|style| book.style(style));
            match style.and_then(|style| style.fill) {
                Some(fill) => drawn.fills.push((filled(room), colour(fill))),
                // The lines between the cells it is made of are not drawn.
                None => drawn
                    .covers
                    .push(area(room[0], room[1], room[2] - hair, room[3] - hair)),
            }
            if let (Some(cell), Some(style)) = (cell, style)
                && merge[0] >= across.first
                && merge[1] >= down.first
            {
                self.say(
                    &cell.value,
                    style,
                    room,
                    room[0]..room[2],
                    &[],
                    window,
                    &mut drawn,
                );
            }
        }
        drawn
    }

    /// How far to either side what a cell says may run: to the nearest
    /// cell of its row that holds something, or is part of a merged one.
    fn run_of(
        &self,
        row: Option<&sheet::Row>,
        column: u32,
        index: u32,
        merged: &[[u32; 4]],
        across: &Band,
    ) -> Range<f32> {
        let mut first = across.first;
        let mut last = across.last;
        if let Some(row) = row {
            let at = row.cells.partition_point(|cell| cell.column < column);
            let said = |cell: &&sheet::Cell| cell.value != Value::Blank;
            if let Some(before) = row.cells[..at].iter().rev().take(64).find(said) {
                first = first.max(before.column + 1);
            }
            let after = row.cells.get(at + 1..).unwrap_or_default();
            if let Some(after) = after.iter().take(64).find(said) {
                last = last.min(after.column.saturating_sub(1));
            }
        }
        for merge in merged {
            if (merge[1]..=merge[3]).contains(&index) {
                if merge[2] < column {
                    first = first.max(merge[2] + 1);
                } else if merge[0] > column {
                    last = last.min(merge[0] - 1);
                }
            }
        }
        let origin = f32::from(self.origin.x);
        let from = self
            .place(across, self.sheet.columns.start(first), false)
            .max(origin + across.from - 4000.);
        let to = self
            .place(
                across,
                self.sheet
                    .columns
                    .start(last.saturating_add(1).min(COLUMNS)),
                false,
            )
            .min(origin + across.to + 4000.);
        from..to.max(from)
    }
}

/// Draws the sheet on show into the room it has: the cells in view, the
/// letters and the numbers at their sides, and the bars.
fn paint(bounds: Bounds<Pixels>, scene: &Scene, hovered: bool, window: &mut Window, cx: &mut App) {
    // The reader waits the moment a draw takes before it hands more over.
    let book = scene.book.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(sheet) = book.sheets.get(scene.on) else {
        return;
    };
    let room = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let frame = Frame::of(sheet, room, scene.zoom, scene.scrolled);
    let scale = window.scale_factor().max(0.5);
    let mut painter = Painter {
        book: &book,
        sheet,
        frame: &frame,
        locale: Locale::here(),
        origin: bounds.origin,
        scale,
        hair: 1. / scale,
        fonts: HashMap::new(),
    };
    let hair = painter.hair;
    let (left, top) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let across = frame.bands(false);
    let down = frame.bands(true);
    let sheet_area = area(
        left + frame.head.0,
        top + frame.head.1,
        left + room.0,
        top + room.1,
    );
    window.paint_quad(fill(bounds, c(DECK)));
    window.paint_quad(fill(sheet_area, colour(WHITE)));
    let grid = colour(GRID);
    for band_down in &down {
        for band_across in &across {
            let within = area(
                left + band_across.from,
                top + band_down.from,
                left + band_across.to,
                top + band_down.to,
            );
            let drawn = painter.gather(band_across, band_down, window);
            let columns = painter.spans(band_across, false);
            let rows = painter.spans(band_down, true);
            window.with_content_mask(Some(ContentMask { bounds: within }), |window| {
                if sheet.lines {
                    for column in &columns {
                        window.paint_quad(fill(
                            area(
                                column.to - hair,
                                top + band_down.from,
                                column.to,
                                top + band_down.to,
                            ),
                            grid,
                        ));
                    }
                    for row in &rows {
                        window.paint_quad(fill(
                            area(
                                left + band_across.from,
                                row.to - hair,
                                left + band_across.to,
                                row.to,
                            ),
                            grid,
                        ));
                    }
                }
                for cover in &drawn.covers {
                    window.paint_quad(fill(*cover, colour(WHITE)));
                }
                for (bounds, tint) in &drawn.fills {
                    window.paint_quad(fill(*bounds, *tint));
                }
                for (bounds, tint) in &drawn.lines {
                    window.paint_quad(fill(*bounds, *tint));
                }
                for said in &drawn.said {
                    let clip = said.clip.intersect(&within);
                    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                        match &said.words {
                            Words::Line(line) => {
                                let _ = line.paint(
                                    said.at,
                                    said.line,
                                    TextAlign::Left,
                                    None,
                                    window,
                                    cx,
                                );
                            }
                            Words::Wrapped(lines, align, wide) => {
                                let mut at = said.at;
                                let within = Bounds {
                                    origin: at,
                                    size: size(*wide, said.line),
                                };
                                for line in lines {
                                    let _ =
                                        line.paint(at, said.line, *align, Some(within), window, cx);
                                    at.y += said.line * (line.wrap_boundaries.len() + 1) as f32;
                                }
                            }
                        }
                    });
                }
                for (place, picture) in &scene.pictures {
                    let Some(placed) = sheet.pictures.get(*place) else {
                        continue;
                    };
                    let x = painter.place(band_across, placed.x, false);
                    let y = painter.place(band_down, placed.y, true);
                    let over = area(
                        x,
                        y,
                        x + placed.wide * frame.zoom,
                        y + placed.tall * frame.zoom,
                    );
                    if over.intersects(&within) {
                        let _ = window.paint_image(
                            over,
                            over,
                            Corners::default(),
                            picture.clone(),
                            0,
                            false,
                        );
                    }
                }
            });
        }
    }
    // The line where what is frozen ends.
    let frozen = colour(FROZEN_LINE);
    if frame.frozen.0 > 0
        && let Some(band) = across.first()
    {
        let x = painter.snap(left + band.to);
        window.paint_quad(fill(area(x - hair, top, x, top + room.1), frozen));
    }
    if frame.frozen.1 > 0
        && let Some(band) = down.first()
    {
        let y = painter.snap(top + band.to);
        window.paint_quad(fill(area(left, y - hair, left + room.0, y), frozen));
    }
    // The letters of the columns and the numbers of the rows.
    let text_system = window.text_system().clone();
    let size = (11. * frame.zoom).round();
    let head = |text: String, tint: u32| {
        let run = TextRun {
            len: text.len(),
            font: Font {
                family: UI_FONT.into(),
                features: FontFeatures::default(),
                fallbacks: None,
                weight: FontWeight::NORMAL,
                style: FontStyle::Normal,
            },
            color: c(tint),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        text_system.shape_line(text.into(), px(size), &[run], None)
    };
    let rule = c(LINE_2);
    for band in &across {
        let within = area(left + band.from, top, left + band.to, top + frame.head.1);
        window.with_content_mask(Some(ContentMask { bounds: within }), |window| {
            for column in painter.spans(band, false) {
                let line = head(letters(column.index), TEXT_2);
                let x = (column.from + column.to - f32::from(line.width)) / 2.;
                if f32::from(line.width) + 2. <= column.to - column.from {
                    let _ = line.paint(
                        point(px(painter.snap(x)), px(top)),
                        px(frame.head.1),
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
                window.paint_quad(fill(
                    area(column.to - hair, top, column.to, top + frame.head.1),
                    rule,
                ));
            }
        });
    }
    for band in &down {
        let within = area(left, top + band.from, left + frame.head.0, top + band.to);
        window.with_content_mask(Some(ContentMask { bounds: within }), |window| {
            for row in painter.spans(band, true) {
                // A row that is not read yet has a fainter number.
                let tint = if sheet.known.has(row.index) {
                    TEXT_2
                } else {
                    TEXT_3
                };
                let line = head((row.index + 1).to_string(), tint);
                let tall = f32::from(line.ascent + line.descent).ceil();
                let x = left + (frame.head.0 - f32::from(line.width)) / 2.;
                if tall <= row.to - row.from + 2. {
                    let _ = line.paint(
                        point(
                            px(painter.snap(x)),
                            px(painter.snap((row.from + row.to - tall) / 2.)),
                        ),
                        px(tall),
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
                window.paint_quad(fill(
                    area(left, row.to - hair, left + frame.head.0, row.to),
                    rule,
                ));
            }
        });
    }
    window.paint_quad(fill(
        area(
            left,
            top + frame.head.1 - hair,
            left + room.0,
            top + frame.head.1,
        ),
        rule,
    ));
    window.paint_quad(fill(
        area(
            left + frame.head.0 - hair,
            top,
            left + frame.head.0,
            top + room.1,
        ),
        rule,
    ));
    // The bars, over the sheet. They are quiet until the pointer is there.
    for along in [false, true] {
        let Some([_, _, at, thumb]) = frame.bar(along) else {
            continue;
        };
        let strong = scene.held == Some(along);
        let tint = rgba(if strong {
            0x0000_0099
        } else if hovered {
            0x0000_0066
        } else {
            0x0000_0038
        });
        let inset = 2.;
        let thumb = if along {
            area(
                left + room.0 - BAR + inset,
                top + at,
                left + room.0 - inset,
                top + at + thumb,
            )
        } else {
            area(
                left + at,
                top + room.1 - BAR + inset,
                left + at + thumb,
                top + room.1 - inset,
            )
        };
        window.paint_quad(fill(thumb, tint).corner_radii(px((BAR - 2. * inset) / 2.)));
    }
}

impl Estiba {
    /// The workbook under the cursor, when it shows as sheets, and the room
    /// its sheet had at the last draw.
    fn book_on_show(&mut self) -> Option<(&mut Show, (f32, f32))> {
        let document = self.previews.document.as_mut()?;
        let room = document.room.get();
        match &mut document.state {
            DocState::Book(show) => Some((show, room)),
            _ => None,
        }
    }

    /// The frame of the sheet on show in that room.
    fn sheet_frame(&mut self) -> Option<(Frame, &mut Show)> {
        let zoom = text_scale();
        let (show, room) = self.book_on_show()?;
        let frame = {
            let book = show.feed.book();
            Frame::of(book.sheets.get(show.on)?, room, zoom, show.place().scrolled)
        };
        Some((frame, show))
    }

    /// Notes the row at the top of what scrolls of the sheet on show, where
    /// the view stays while more of the sheet is read.
    fn hold_sheet_row(&mut self) {
        let Some((frame, show)) = self.sheet_frame() else {
            return;
        };
        let top = (show.place().scrolled.1 != f64::MAX)
            .then(|| {
                let book = show.feed.book();
                let rows = &book.sheets.get(show.on)?.rows;
                let at = frame.still.1 + frame.scrolled.1;
                let row = rows.at(at);
                Some((row, at - rows.start(row)))
            })
            .flatten();
        show.place_mut().top = top;
    }

    /// Puts the sheet on show back at the row it was at, after rows above
    /// it were read and turned out to be of another height.
    fn settle_sheet(&mut self) {
        let Some((frame, show)) = self.sheet_frame() else {
            return;
        };
        let Some((row, into)) = show.place().top else {
            return;
        };
        let start = match show.feed.book().sheets.get(show.on) {
            Some(sheet) => sheet.rows.start(row),
            None => return,
        };
        show.place_mut().scrolled.1 = (start + into - frame.still.1).max(0.);
    }

    /// Moves the sheet on show by so many of its own pixels. All the way
    /// down is its end, wherever that turns out to be once it is read.
    pub fn scroll_sheet(&mut self, across: f64, down: f64) {
        let Some((frame, show)) = self.sheet_frame() else {
            return;
        };
        show.place_mut().scrolled = (
            (frame.scrolled.0 + across).clamp(0., frame.most.0),
            if down == f64::MAX {
                f64::MAX
            } else {
                (frame.scrolled.1 + down).clamp(0., frame.most.1)
            },
        );
        self.hold_sheet_row();
    }

    fn sheet_wheel(&mut self, delta: ScrollDelta) {
        let zoom = f64::from(text_scale());
        let (across, down) = match delta {
            // A wheel counts in lines: three of them a turn.
            ScrollDelta::Lines(lines) => (
                f64::from(lines.x) * STEP_ACROSS / 3.,
                f64::from(lines.y) * STEP_DOWN / 3.,
            ),
            ScrollDelta::Pixels(pixels) => (
                f64::from(f32::from(pixels.x)) / zoom,
                f64::from(f32::from(pixels.y)) / zoom,
            ),
        };
        self.scroll_sheet(-across, -down);
    }

    /// A press in the view, at a place counted from its corner: on the
    /// thumb of a bar it takes hold of it, and beside the thumb it goes a
    /// screen that way.
    fn press_sheet_bar(&mut self, x: f32, y: f32) -> bool {
        let Some((frame, show)) = self.sheet_frame() else {
            return false;
        };
        for down in [true, false] {
            let Some([from, track, at, thumb]) = frame.bar(down) else {
                continue;
            };
            let (along, beside, room) = if down {
                (y, x, frame.room.0)
            } else {
                (x, y, frame.room.1)
            };
            if beside < room - BAR || along < from || along > from + track {
                continue;
            }
            if (at..=at + thumb).contains(&along) {
                show.held = Some((down, along - at));
            } else {
                let screen = f64::from((track / frame.zoom) * 0.9);
                let by = if along < at { -screen } else { screen };
                if down {
                    self.scroll_sheet(0., by);
                } else {
                    self.scroll_sheet(by, 0.);
                }
            }
            return true;
        }
        false
    }

    /// The pointer moved with a bar held.
    fn drag_sheet_bar(&mut self, x: f32, y: f32) -> bool {
        let Some((frame, show)) = self.sheet_frame() else {
            return false;
        };
        let Some((down, grip)) = show.held else {
            return false;
        };
        let to = frame.scrolled_to(down, if down { y } else { x } - grip);
        show.place_mut().scrolled = if !down {
            (to, frame.scrolled.1)
        } else if to >= frame.most.1 {
            // Held at the bottom, it stays at the end as the sheet is read.
            (frame.scrolled.0, f64::MAX)
        } else {
            (frame.scrolled.0, to)
        };
        self.hold_sheet_row();
        true
    }

    /// Goes `by` sheets on in the workbook on show, or back.
    pub fn turn_sheet(&mut self, by: i32) {
        let Some((show, _)) = self.book_on_show() else {
            return;
        };
        let sheets = show.feed.book().sheets.len();
        let to = show
            .on
            .saturating_add_signed(by as isize)
            .min(sheets.saturating_sub(1));
        self.show_sheet(to);
    }

    pub fn show_sheet(&mut self, sheet: usize) {
        let Some((show, _)) = self.book_on_show() else {
            return;
        };
        let dropped = show.turn_to(sheet);
        show.tabs.scroll_to_item(sheet);
        self.old_pictures.extend(dropped);
    }

    /// What Ctrl and a key do with the sheet on show.
    pub fn sheet_key(&mut self, key: &str) {
        match key {
            "up" => self.scroll_sheet(0., -STEP_DOWN),
            "down" => self.scroll_sheet(0., STEP_DOWN),
            "left" => self.scroll_sheet(-STEP_ACROSS, 0.),
            "right" => self.scroll_sheet(STEP_ACROSS, 0.),
            "home" => self.scroll_sheet(f64::MIN, f64::MIN),
            "end" => self.scroll_sheet(0., f64::MAX),
            "pageup" => self.turn_sheet(-1),
            "pagedown" => self.turn_sheet(1),
            _ => {}
        }
    }

    /// Draws the workbook under the cursor again whenever more of it is
    /// read, for as long as it is the one on show.
    pub fn watch_sheets(&mut self, cx: &mut Context<Self>) {
        let Some(document) = &self.previews.document else {
            return;
        };
        let stop = document.stop.clone();
        cx.spawn(async move |this, cx| {
            loop {
                let busy = this.update(cx, |this, cx| {
                    let document = this.previews.document.as_mut()?;
                    let DocState::Book(show) = &mut document.state else {
                        return None;
                    };
                    if !Arc::ptr_eq(&document.stop, &stop) {
                        return None;
                    }
                    let (read, busy) = (show.feed.stamp(), show.feed.busy());
                    if std::mem::replace(&mut show.seen, read) != read {
                        this.settle_sheet();
                        cx.notify();
                    }
                    Some(busy)
                });
                let Ok(Some(busy)) = busy else {
                    break;
                };
                // Often while the reader is at work, seldom while it rests.
                let pause = Duration::from_millis(if busy { 40 } else { 120 });
                cx.background_executor().timer(pause).await;
            }
        })
        .detach();
    }

    /// Decodes the next picture the sheet on show is waiting for, in the
    /// background, one at a time.
    pub fn load_sheet_pictures(&mut self, cx: &mut Context<Self>) {
        let Some(document) = &mut self.previews.document else {
            return;
        };
        let DocState::Book(show) = &mut document.state else {
            return;
        };
        if show.loading {
            return;
        }
        let Some((index, file)) = show.next() else {
            return;
        };
        show.loading = true;
        let (path, stop) = (document.path.clone(), document.stop.clone());
        cx.spawn(async move |this, cx| {
            let picture = cx
                .background_spawn(async move {
                    let pixels = slides::pixels(&path, &file)?;
                    Some(Arc::new(RenderImage::new([image::Frame::new(pixels)])))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                // The cursor may be on another file by now.
                match &mut this.previews.document {
                    Some(document) if Arc::ptr_eq(&document.stop, &stop) => {
                        if let DocState::Book(show) = &mut document.state {
                            show.loading = false;
                            show.take(index, picture);
                        }
                    }
                    _ => this.old_pictures.extend(picture),
                }
                this.load_sheet_pictures(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The tabs of the sheets, along the bottom as a workbook has them.
    fn sheet_tabs(&self, show: &Show, cx: &mut Context<Self>) -> AnyElement {
        let sheets: Vec<(SharedString, Option<u32>)> = show
            .feed
            .book()
            .sheets
            .iter()
            .map(|sheet| (SharedString::new(sheet.name.as_str()), sheet.tab))
            .collect();
        let tabs = sheets.into_iter().enumerate().map(|(index, (name, tint))| {
            let on = index == show.on;
            div()
                .id(("sheet-tab", index))
                .h_full()
                .flex_none()
                .max_w(scaled(200.))
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(6.))
                .text_color(c(if on { TEXT } else { TEXT_2 }))
                .when(on, |tab| {
                    tab.bg(c(RAISED)).font_weight(FontWeight::SEMIBOLD)
                })
                .when(!on, |tab| {
                    tab.cursor_pointer().hover(|style| style.bg(c(HOVER)))
                })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.show_sheet(index);
                    cx.notify();
                }))
                // The colour the file gives the tab, as a dot before its
                // name.
                .when_some(tint, |tab, tint| {
                    tab.child(
                        div()
                            .size(px(8.))
                            .flex_none()
                            .rounded(px(2.))
                            .bg(colour(tint)),
                    )
                })
                .child(clipped(name))
        });
        div()
            .id("sheet-tabs")
            .h(scaled(26.))
            .flex_none()
            .flex()
            .overflow_x_scroll()
            .track_scroll(&show.tabs)
            .bg(c(DECK))
            .text_size(scaled(12.))
            .children(tabs)
            .into_any_element()
    }

    /// The workbook under the cursor: the sheet on show, and the tabs of
    /// all of them under it.
    pub fn render_sheets(
        &self,
        around: Around,
        entry: &Entry,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let document = self
            .previews
            .document
            .as_ref()
            .filter(|document| document.path == entry.path);
        let Some((document, show)) = document.and_then(|document| match &document.state {
            DocState::Book(show) => Some((document, show)),
            _ => None,
        }) else {
            return around.frame.into_any_element();
        };
        let zoom = text_scale();
        let scrolled = show.place().scrolled;
        let looked = {
            let book = show.feed.book();
            book.sheets.get(show.on).map(|sheet| {
                // The rows in view are the ones to read first.
                let frame = Frame::of(sheet, document.room.get(), zoom, scrolled);
                if let Some(band) = frame.bands(true).last() {
                    let tall = f64::from((band.to - band.from).max(0.) / frame.zoom);
                    show.ask(sheet.rows.at(band.at), sheet.rows.at(band.at + tall));
                }
                let pictures = sheet
                    .pictures
                    .iter()
                    .enumerate()
                    .filter_map(|(place, placed)| Some((place, show.picture(placed.picture)?)))
                    .collect();
                (book.more, pictures)
            })
        };
        let Some((more, pictures)) = looked else {
            return around.frame.into_any_element();
        };
        let place = (more > 0).then(|| {
            tn!(
                more,
                "{} more sheet is not shown.",
                "{} more sheets are not shown."
            )
        });
        let scene = Scene {
            book: show.feed.shared(),
            on: show.on,
            scrolled,
            zoom,
            pictures,
            held: show.held.map(|(down, _)| down),
        };
        let room = document.room.clone();
        let this = cx.entity();
        let grid = canvas(
            move |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox: Hitbox, window, cx| {
                let measured = (
                    f32::from(bounds.size.width).floor(),
                    f32::from(bounds.size.height).floor(),
                );
                if room.replace(measured) != measured {
                    window.request_animation_frame();
                }
                paint(bounds, &scene, hitbox.is_hovered(window), window, cx);
                this.update(cx, |this, cx| this.load_sheet_pictures(cx));
                let within = move |position: gpui::Point<Pixels>| {
                    (
                        f32::from(position.x - bounds.origin.x),
                        f32::from(position.y - bounds.origin.y),
                    )
                };
                window.on_mouse_event({
                    let (this, hitbox) = (this.clone(), hitbox.clone());
                    move |event: &ScrollEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble && hitbox.should_handle_scroll(window) {
                            this.update(cx, |this, cx| {
                                this.sheet_wheel(event.delta);
                                cx.notify();
                            });
                            cx.stop_propagation();
                        }
                    }
                });
                window.on_mouse_event({
                    let (this, hitbox) = (this.clone(), hitbox.clone());
                    move |event: &MouseDownEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble
                            && event.button == MouseButton::Left
                            && hitbox.is_hovered(window)
                        {
                            let (x, y) = within(event.position);
                            this.update(cx, |this, cx| {
                                if this.press_sheet_bar(x, y) {
                                    cx.notify();
                                }
                            });
                        }
                    }
                });
                window.on_mouse_event({
                    let this = this.clone();
                    move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Bubble
                            && event.pressed_button == Some(MouseButton::Left)
                        {
                            let (x, y) = within(event.position);
                            this.update(cx, |this, cx| {
                                if this.drag_sheet_bar(x, y) {
                                    cx.notify();
                                }
                            });
                        }
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                        this.update(cx, |this, cx| {
                            if let Some((show, _)) = this.book_on_show()
                                && show.held.take().is_some()
                            {
                                cx.notify();
                            }
                        });
                    }
                });
            },
        )
        .size_full();
        around.show(
            place,
            div()
                .flex_1()
                .min_h(px(120.))
                .rounded(px(4.))
                .bg(c(CHROME))
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(div().flex_1().min_h_0().child(grid))
                .child(self.sheet_tabs(show, cx)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sheet::Axis;

    fn sheet(columns: u32, rows: u32) -> Sheet {
        let mut sheet = Sheet::new("S".into(), Axis::new(64.), Axis::new(20.));
        sheet.used = (columns, rows);
        sheet
    }

    #[test]
    fn a_sheet_scrolls_as_far_as_it_goes_and_no_further() {
        // Ten columns and a hundred rows, and a little more: 768 by 2080.
        let sheet = sheet(10, 100);
        let frame = Frame::of(&sheet, (428., 320.), 1., (9999., -5.));
        assert_eq!(frame.head, (35., 20.));
        assert_eq!(frame.most, (768. - 393., 2080. - 300.));
        assert_eq!(frame.scrolled, (375., 0.));
        // A room larger than the sheet has nowhere to go.
        let frame = Frame::of(&sheet, (4000., 4000.), 1., (50., 50.));
        assert_eq!((frame.most, frame.scrolled), ((0., 0.), (0., 0.)));
        assert_eq!((frame.bar(false), frame.bar(true)), (None, None));
        // With larger text everything of the sheet is larger with it.
        let frame = Frame::of(&sheet, (428., 320.), 1.3, (0., 0.));
        assert_eq!(frame.head, (46., 26.));
        // A million rows: the numbers get the room of seven figures.
        let long = self::sheet(3, 1_000_000);
        assert_eq!(Frame::of(&long, (800., 600.), 1., (0., 0.)).head.0, 63.);
    }

    #[test]
    fn what_is_frozen_stays_while_it_leaves_room() {
        let mut sheet = sheet(10, 100);
        sheet.frozen = (1, 2);
        let frame = Frame::of(&sheet, (428., 320.), 1., (100., 200.));
        assert_eq!((frame.frozen, frame.still), ((1, 2), (64., 40.)));
        let across = frame.bands(false);
        assert_eq!(across.len(), 2);
        assert_eq!(
            (across[0].from, across[0].to, across[0].at, across[0].last),
            (35., 99., 0., 0)
        );
        assert_eq!(
            (across[1].from, across[1].to, across[1].at, across[1].first),
            (99., 428., 164., 1)
        );
        let down = frame.bands(true);
        assert_eq!((down[1].from, down[1].at, down[1].first), (60., 240., 2));
        // Six frozen columns would leave the rest no room in a narrow one.
        sheet.frozen = (6, 0);
        let frame = Frame::of(&sheet, (428., 320.), 1., (0., 0.));
        assert_eq!((frame.frozen, frame.still), ((0, 0), (0., 0.)));
        assert_eq!(frame.bands(false).len(), 1);
    }

    #[test]
    fn a_bar_shows_how_much_is_in_view_and_takes_the_sheet_where_it_goes() {
        let sheet = sheet(10, 100);
        let frame = Frame::of(&sheet, (428., 320.), 1., (0., 890.));
        // The track down is from under the letters to above the bar
        // across: 290 pixels for a sheet of 2080 with 300 in view.
        let [from, track, at, thumb] = frame.bar(true).unwrap();
        assert_eq!((from, track), (20., 290.));
        assert!((thumb - 290. * 290. / 2070.).abs() < 0.01);
        assert!((at - (20. + (290. - thumb) / 2.)).abs() < 0.01);
        assert_eq!(frame.scrolled_to(true, from), 0.);
        assert_eq!(frame.scrolled_to(true, from + track - thumb), 1780.);
        assert_eq!(frame.scrolled_to(true, 9999.), 1780.);
        assert!((frame.scrolled_to(true, at) - 890.).abs() < 0.01);
    }
}
