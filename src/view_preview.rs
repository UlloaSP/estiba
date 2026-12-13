//! The previews that have a module of their own: the bytes of a file, the
//! checksums of one, a picture only Windows decodes, and a document: a page
//! of Markdown, the text of an Office file, the specimen of a font. The
//! slides of a presentation are in `view_slides`.

use std::{rc::Rc, sync::atomic::Ordering};

use gpui::{
    AnyElement, ClickEvent, Context, Div, FontStyle, FontWeight, HighlightStyle,
    InteractiveElement, IntoElement, ParentElement, ScrollEvent, SharedString, Stateful,
    StatefulInteractiveElement, StrikethroughStyle, Styled, StyledImage, StyledText,
    UnderlineStyle, canvas, div, img, list, prelude::FluentBuilder, px, relative,
};

use crate::{
    app::Estiba,
    files::{self, Entry, format_size},
    hex,
    lang::{t, tf},
    markdown::{self, Block, Marker, Part, Rich},
    preview::{DocKind, DocState, Hex, PictureState, Room, Sum, SumState, hex_line_h},
    theme::*,
    ui::{clipped, icon, meter, tip, tool_button},
    view_browse::{message, whole},
};

/// What stands around what a preview shows: the name with its buttons, a
/// line that says what the file is, and under it, when asked for, all that
/// is known of it. What the preview shows gets the room that is left.
pub(crate) struct Around {
    pub frame: Div,
    pub head: Div,
    pub summary: String,
    pub facts: AnyElement,
    /// A file with something to show keeps its facts away until asked.
    pub show_facts: bool,
    pub sums: Option<AnyElement>,
    pub actions: AnyElement,
    /// Whether the buttons stay under what is shown: the ones of the
    /// Recycle Bin and of an archive do, and the others are in the head.
    pub keep_actions: bool,
}

impl Around {
    /// The name, with the line under it and what goes at its right end.
    fn top(head: Div, summary: String, right: Option<String>) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(4.))
            .child(head)
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .text_size(scaled(12.))
                    .line_height(scaled(16.))
                    .text_color(c(TEXT_3))
                    .child(clipped(summary).flex_1())
                    .children(right.map(|right| div().flex_none().child(right))),
            )
    }

    /// With what the file shows in the room between the name and the rest.
    pub fn show(self, right: Option<String>, content: impl IntoElement) -> AnyElement {
        self.frame
            .child(Self::top(self.head, self.summary, right))
            .child(content)
            .when(self.show_facts, |frame| {
                frame.child(
                    div()
                        .id("preview-facts")
                        .flex_none()
                        .max_h(relative(0.4))
                        .overflow_y_scroll()
                        .child(self.facts),
                )
            })
            .children(self.sums)
            .when(self.keep_actions, |frame| frame.child(self.actions))
            .into_any_element()
    }

    /// For a file the preview cannot draw: its icon, why there is nothing
    /// more, and what is known of it.
    pub fn nothing(self, entry: &Entry, why: String) -> AnyElement {
        self.frame
            .child(self.head)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(14.))
                    .child(
                        div()
                            .size(px(56.))
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(c(LINE_2))
                            .child(icon(entry.category.icon(), 24., entry.category.color())),
                    )
                    .child(
                        div()
                            .max_w(scaled(360.))
                            .text_center()
                            .text_color(c(TEXT_2))
                            .child(why),
                    )
                    .child(
                        div()
                            .w_full()
                            .max_w(scaled(320.))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(self.facts)
                            .children(self.sums),
                    )
                    .child(self.actions),
            )
            .into_any_element()
    }

    /// For what is a list itself: the facts stay, and the list is under them.
    pub fn list(self, content: impl IntoElement) -> AnyElement {
        self.frame
            .child(self.head)
            .child(self.facts)
            .child(content)
            .into_any_element()
    }
}

/// A stretch of a page with its bold, slanted, underlined, struck, code and
/// linked parts.
fn rich_text(rich: &Rich) -> StyledText {
    let highlights = rich.marks.iter().map(|(range, marks)| {
        let has = |mark: u8| marks & mark != 0;
        let style = HighlightStyle {
            font_weight: has(markdown::STRONG).then_some(FontWeight::SEMIBOLD),
            font_style: has(markdown::EMPHASIS).then_some(FontStyle::Italic),
            background_color: has(markdown::CODE).then(|| c(DECK)),
            // A link has a quiet line under it, and what the document itself
            // underlines has one in the colour of its text.
            underline: has(markdown::LINK | markdown::UNDERLINED).then(|| UnderlineStyle {
                thickness: px(1.),
                color: (!has(markdown::UNDERLINED)).then(|| c(TEXT_3)),
                wavy: false,
            }),
            strikethrough: has(markdown::STRUCK).then(|| StrikethroughStyle {
                thickness: px(1.),
                color: None,
            }),
            ..Default::default()
        };
        (range.clone(), style)
    });
    StyledText::new(SharedString::from(rich.text.clone())).with_highlights(highlights)
}

/// The widest the text of a page runs, at 100 %. On a wider area the page
/// stands in the middle: a longer line loses the eye on its way back.
const MEASURE: f32 = 720.;
/// The room one letter is counted as taking, to tell how wide a column of a
/// table wants to be before anything is drawn.
const LETTER: f32 = 8.;

/// The most letters on one line of a text.
fn longest_line(text: &str) -> usize {
    text.lines()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(0)
}

/// A table with a column as wide as what is in it asks for, between a least
/// and a most. With room to spare the columns share it, and with too little
/// they narrow down to their least and then the table scrolls sideways,
/// rather than squeeze every cell to a letter a line. Gives the width the
/// table would like as well.
fn page_table(rows: &[Vec<Rich>], id: usize) -> (Stateful<Div>, f32) {
    const GAP: f32 = 16.;
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let wanted: Vec<f32> = (0..columns)
        .map(|column| {
            let letters = rows
                .iter()
                .filter_map(|row| row.get(column))
                .map(|cell| longest_line(&cell.text))
                .max()
                .unwrap_or(0);
            (letters as f32 * LETTER).clamp(36., 320.)
        })
        .collect();
    let gaps = GAP * columns.saturating_sub(1) as f32;
    let least: f32 = wanted.iter().map(|width| width.min(104.)).sum::<f32>() + gaps;
    let empty = Rich::default();
    let lines = rows.iter().enumerate().map(|(row, cells)| {
        div()
            .flex()
            .gap(scaled(GAP))
            .py(px(5.))
            .border_b_1()
            .border_color(c(LINE))
            .when(row == 0, |row| row.font_weight(FontWeight::SEMIBOLD))
            .children(wanted.iter().enumerate().map(|(column, width)| {
                div()
                    .flex_grow(*width)
                    .flex_basis(scaled(*width))
                    .min_w(scaled(width.min(104.)))
                    .overflow_hidden()
                    .child(rich_text(cells.get(column).unwrap_or(&empty)))
            }))
    });
    let table = div()
        .id(("page-table", id))
        .w_full()
        .overflow_x_scroll()
        .restrict_scroll_to_axis()
        .child(
            div()
                .w_full()
                .min_w(scaled(least))
                .flex()
                .flex_col()
                .children(lines),
        );
    (table, wanted.iter().sum::<f32>() + gaps)
}

/// The cells of a spreadsheet between lines, under the letters of their
/// columns and beside the numbers of their rows, with the name of the sheet
/// over them. Every column is as wide as what is in it asks for, and a
/// sheet wider than the page scrolls sideways. Merged cells are one cell.
fn page_sheet(sheet: &markdown::Sheet, id: usize) -> (Div, f32) {
    let numbers = sheet
        .rows
        .iter()
        .map(|(number, _)| number.to_string().len())
        .max()
        .unwrap_or(1) as f32
        * LETTER
        + 16.;
    let wanted: Vec<f32> = (0..sheet.columns.len())
        .map(|column| {
            let letters = sheet
                .rows
                .iter()
                .filter_map(|(_, cells)| cells.get(column))
                // A merged cell has the room of all its columns.
                .filter(|cell| cell.span == 0)
                .map(|cell| longest_line(&cell.text))
                .max()
                .unwrap_or(0);
            (letters as f32 * LETTER + 18.).clamp(56., 280.)
        })
        .collect();
    let width = numbers + wanted.iter().sum::<f32>();
    // The line under a cell is its own, so that one merged with the cell
    // below has none.
    let cell = |width: f32, open_below: bool| {
        div()
            .w(scaled(width))
            .flex_none()
            .px(px(8.))
            .py(px(3.))
            .border_r_1()
            .when(!open_below, |cell| cell.border_b_1())
            .border_color(c(LINE))
            .overflow_hidden()
    };
    let head =
        div()
            .flex()
            .text_size(scaled(12.))
            .text_color(c(TEXT_3))
            .child(cell(numbers, false))
            .children(
                sheet.columns.iter().zip(&wanted).map(|(letters, width)| {
                    cell(*width, false).text_center().child(letters.clone())
                }),
            );
    let rows = sheet.rows.iter().map(|(number, cells)| {
        div()
            .flex()
            .child(
                cell(numbers, false)
                    .text_size(scaled(12.))
                    .text_color(c(TEXT_3))
                    .text_right()
                    .child(number.to_string()),
            )
            .children(
                cells
                    .iter()
                    .enumerate()
                    .filter(|(column, held)| !held.covered && *column < wanted.len())
                    .map(|(column, held)| {
                        let last = (column + usize::from(held.span)).min(wanted.len() - 1);
                        // Figures stand at the right of their column, as a
                        // sheet has them.
                        cell(wanted[column..=last].iter().sum(), held.open_below)
                            .when(held.figure, |cell| cell.text_right())
                            .child(SharedString::from(held.text.clone()))
                    }),
            )
    });
    let grid = div()
        .id(("page-sheet", id))
        .w_full()
        .overflow_x_scroll()
        .restrict_scroll_to_axis()
        .child(
            div()
                .w(scaled(width) + px(1.))
                .flex()
                .flex_col()
                .border_t_1()
                .border_l_1()
                .border_color(c(LINE))
                .child(head)
                .children(rows),
        );
    let titled = div()
        .flex()
        .flex_col()
        .child(
            div()
                .text_size(scaled(17.))
                .line_height(scaled(23.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(SharedString::from(sheet.name.clone())),
        )
        .when(!sheet.note.is_empty(), |titled| {
            titled.child(
                div()
                    .text_color(c(TEXT_2))
                    .child(SharedString::from(sheet.note.clone())),
            )
        })
        .when(!sheet.columns.is_empty(), |titled| {
            titled.child(div().pt(px(10.)).child(grid))
        });
    (titled, width + 1.)
}

/// One block of a page: its room above, its place in a list or a quote, and
/// the heading, paragraph, code, rule, table or picture itself. `centred`
/// puts it in the middle of a room wider than it. The sheets of a workbook
/// start at the left instead, each under the one before, as cells do.
fn page_block(block: &Block, first: bool, last: bool, centred: bool) -> Div {
    // What tells this block from the others of its page, for what keeps how
    // far a table of it is scrolled.
    let id = std::ptr::from_ref(block) as usize;
    let mut measure = MEASURE;
    let body = match &block.part {
        Part::Heading(level, rich) => {
            let (size, line) = match level {
                1 => (20., 26.),
                2 => (17., 23.),
                3 => (15., 21.),
                _ => (13., 20.),
            };
            div()
                .text_size(scaled(size))
                .line_height(scaled(line))
                .font_weight(FontWeight::SEMIBOLD)
                .child(rich_text(rich))
        }
        Part::Paragraph(rich) => div().child(rich_text(rich)),
        // A line longer than the page goes on under itself: nothing of the
        // code is out of reach.
        Part::Code(code) => div()
            .px(px(10.))
            .py(px(8.))
            .rounded(px(4.))
            .bg(c(DECK))
            .overflow_hidden()
            .font_family(MONO_FONT)
            .text_size(scaled(12.))
            .line_height(scaled(18.))
            .children(code.lines().map(|line| {
                div()
                    .min_h(scaled(18.))
                    .child(SharedString::from(line.to_string()))
            })),
        Part::Rule => div().my(px(4.)).h(px(1.)).bg(c(LINE)),
        Part::Table(rows) => {
            let (table, wanted) = page_table(rows, id);
            measure = measure.max(wanted);
            div().child(table)
        }
        Part::Sheet(sheet) => {
            let (grid, wanted) = page_sheet(sheet, id);
            measure = measure.max(wanted);
            grid
        }
        Part::Picture(picture) => match &picture.source {
            // As wide as the document has it, and no wider than the page.
            markdown::Source::Drawn(drawn) => div().py(px(2.)).child(
                div()
                    .w_full()
                    .max_w(px(picture.width.max(1.)))
                    .aspect_ratio(picture.width.max(1.) / picture.height.max(1.))
                    .relative()
                    .child(img(drawn.clone()).absolute().top_0().left_0().size_full()),
            ),
            _ => div(),
        },
    };
    let above = match (&block.part, &block.marker) {
        _ if first => 0.,
        (Part::Heading(1 | 2, _) | Part::Sheet(_), _) => 18.,
        (Part::Heading(..), _) => 14.,
        (_, Some(_)) => 4.,
        _ => 10.,
    };
    // A quote stands further in and in a quieter colour. It has no bar down
    // its side.
    let inset =
        f32::from(block.depth.saturating_sub(1).min(6)) * 18. + if block.quoted { 14. } else { 0. };
    let marker = match &block.marker {
        Some(Marker::Bullet) => div().w(scaled(24.)).child("\u{2022}"),
        Some(Marker::Number(number)) => div().w(scaled(24.)).child(format!("{number}.")),
        // A label takes the room it needs: "viii." and "2.1.3" are wider
        // than a number.
        Some(Marker::Label(label)) => div()
            .min_w(scaled(24.))
            .pr(px(6.))
            .child(SharedString::from(label.clone())),
        Some(Marker::Task(done)) => div().w(scaled(24.)).pt(px(4.)).child(if *done {
            icon("icons/check.svg", 12., TEXT_2)
        } else {
            icon("icons/square.svg", 12., TEXT_3)
        }),
        None => div().w(scaled(24.)),
    };
    // Without a width of its own, a block in the list is as wide as its
    // longest line and nothing wraps.
    div()
        .w_full()
        .flex()
        .when(centred, |row| row.justify_center())
        .line_height(scaled(20.))
        .pt(px(above + if first { 12. } else { 0. }))
        .pb(px(if last { 12. } else { 0. }))
        .px(px(16.))
        .when(block.quoted, |row| row.text_color(c(TEXT_2)))
        .child(
            div()
                .w_full()
                .max_w(scaled(measure))
                .flex()
                .pl(px(inset))
                .when(block.depth > 0, |row| {
                    row.child(marker.flex_none().text_color(c(TEXT_3)))
                })
                .child(div().flex_1().min_w_0().child(body)),
        )
}

/// A checksum in groups of eight characters, which the eye can follow from
/// one to the next and a narrow column can break between.
fn in_groups(sum: &str) -> String {
    let mut text = String::with_capacity(sum.len() + sum.len() / 8);
    for (place, letter) in sum.chars().enumerate() {
        if place > 0 && place % 8 == 0 {
            text.push(' ');
        }
        text.push(letter);
    }
    text
}

impl Estiba {
    /// The button that asks for the checksums of the file under the cursor.
    /// A folder has none, and neither has a file kept in the cloud.
    pub fn checksum_button(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        self.can_checksum().then(|| {
            tool_button("preview-checksums", "icons/hash.svg", false)
                .tooltip(tip(t("Checksums"), self.first_key("browse.checksums")))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.checksums(cx);
                    cx.notify();
                }))
        })
    }

    /// The checksums of the file under the cursor as lines of the list of
    /// facts: how far the reading is, then both, each copied with a click.
    pub fn render_checksums(&self, entry: &Entry, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sums = self.previews.sums.as_ref()?;
        if sums.path != entry.path {
            return None;
        }
        let line = |label: &'static str| {
            div().flex().gap(px(8.)).child(
                div()
                    .w(scaled(104.))
                    .flex_none()
                    .text_color(c(TEXT_3))
                    .child(label),
            )
        };
        let lines = div().flex().flex_col().gap(px(4.));
        let lines = match &sums.state {
            SumState::Reading => {
                let read = sums.read.load(Ordering::Relaxed).min(sums.size);
                let fraction = if sums.size > 0 {
                    read as f32 / sums.size as f32
                } else {
                    0.
                };
                lines.child(
                    line(t("Checksums")).child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(meter(fraction, 48., 4., BONE, METER_TRACK))
                            .child(clipped(tf!(
                                "Reading, {} of {}",
                                format_size(read),
                                format_size(sums.size)
                            ))),
                    ),
                )
            }
            SumState::Failed(reason) => {
                lines.child(line(t("Checksums")).child(div().flex_1().min_w_0().child(*reason)))
            }
            SumState::Done(found) => lines.children(Sum::BOTH.into_iter().map(|which| {
                line(which.label())
                    .id(which.label())
                    .mx(px(-4.))
                    .px(px(4.))
                    .rounded(px(3.))
                    .cursor_pointer()
                    .hover(|style| style.bg(c(HOVER)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(MONO_FONT)
                            .text_size(scaled(12.))
                            .child(in_groups(which.of(found))),
                    )
                    .child(icon("icons/copy.svg", 14., TEXT_3).mt(px(2.)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.copy_checksum(which, cx);
                        cx.notify();
                    }))
            })),
        };
        Some(lines.into_any_element())
    }

    /// The picture of a preview, whole in the area around it. A kind only
    /// Windows decodes shows once Windows has, and the rest are GPUI's to
    /// read.
    pub fn preview_picture(&self, entry: &Entry) -> AnyElement {
        match &self.previews.picture {
            Some(picture) if picture.path == entry.path => match &picture.state {
                PictureState::Shown(picture) => whole(img(picture.clone())).into_any_element(),
                _ => div().into_any_element(),
            },
            _ => whole(img(entry.path.clone()))
                .with_fallback(|| message(t("This image could not be decoded.")).into_any_element())
                .into_any_element(),
        }
    }

    /// A Markdown file as a page, the text of an Office document, or the
    /// specimen of a font.
    pub fn render_document(&self, around: Around, entry: &Entry) -> AnyElement {
        let document = self.previews.document.as_ref();
        let Some(document) = document.filter(|document| document.path == entry.path) else {
            return around.frame.into_any_element();
        };
        if let DocState::Failed(reason) = document.state {
            return around.nothing(entry, reason.into());
        }
        if document.kind == DocKind::Font {
            let room = document.room.clone();
            let picture = match &document.state {
                DocState::Specimen(picture) => Some(picture.clone()),
                _ => None,
            };
            return around.show(
                None,
                div()
                    .flex_1()
                    .min_h(px(120.))
                    .rounded(px(4.))
                    .bg(c(CHROME))
                    .relative()
                    .overflow_hidden()
                    .child(
                        // Measures the room, which decides where the
                        // lines of the specimen break.
                        canvas(
                            move |bounds, window, _| {
                                let measured = (
                                    f32::from(bounds.size.width).floor(),
                                    f32::from(bounds.size.height).floor(),
                                );
                                if room.replace(measured) != measured {
                                    window.request_animation_frame();
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    )
                    .when_some(picture, |area, picture| area.child(whole(img(picture)))),
            );
        }
        let (blocks, cut) = match &document.state {
            DocState::Page { blocks, cut } => (blocks.clone(), *cut),
            _ => (Rc::new(Vec::new()), false),
        };
        let centred = !blocks
            .iter()
            .any(|block| matches!(block.part, Part::Sheet(_)));
        around.show(
            cut.then(|| t("The start of it").to_string()),
            div()
                .flex_1()
                .min_h_0()
                .rounded(px(4.))
                .bg(c(CHROME))
                .overflow_hidden()
                .child(
                    list(document.scroll.clone(), move |index, _, _| {
                        page_block(
                            &blocks[index],
                            index == 0,
                            index + 1 == blocks.len(),
                            centred,
                        )
                        .into_any_element()
                    })
                    .size_full(),
                ),
        )
    }

    /// The bytes of a file as lines of offset, hex and text. Only the lines
    /// that fit are drawn: the wheel and the keys change which.
    pub fn render_hex(&self, around: Around, hex: &Hex, cx: &mut Context<Self>) -> AnyElement {
        let per_line = hex.per_line();
        let digits = hex.digits();
        let room = hex.room.clone();
        let fit = hex.lines_shown();
        let lines = (0..fit)
            .map(|line| hex.top + line * per_line as u64)
            .take_while(|&offset| offset < hex.size)
            .map(|offset| {
                let text = match hex.line_bytes(offset) {
                    Some(bytes) => {
                        let line = hex::line(offset, bytes, per_line, digits);
                        let colour = |colour: u32| HighlightStyle::color(c(colour));
                        let highlights = std::iter::once((line.offset, colour(GUTTER_TEXT)))
                            .chain(line.zeros.into_iter().map(|zero| (zero, colour(TEXT_3))))
                            .chain(std::iter::once((line.characters, colour(TEXT_2))));
                        StyledText::new(line.text).with_highlights(highlights)
                    }
                    // Not read yet: the offset holds the line's place.
                    None => {
                        let text = format!("{offset:0digits$X}");
                        StyledText::new(text)
                            .with_highlights([(0..digits, HighlightStyle::color(c(GUTTER_TEXT)))])
                    }
                };
                div()
                    .h(px(hex_line_h()))
                    .flex_none()
                    .whitespace_nowrap()
                    .child(text)
            });

        // Under a kilobyte the size on the left is already exact.
        let bytes = (hex.size >= 1024).then(|| files::plural(hex.size, "byte", "bytes"));
        around.show(
            bytes,
            div()
                .id("hex-preview")
                .flex_1()
                .min_h_0()
                .py(px(8.))
                .px(px(10.))
                .rounded(px(4.))
                .bg(c(CHROME))
                .font_family(MONO_FONT)
                .text_size(scaled(12.))
                .line_height(px(hex_line_h()))
                .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                    this.hex_wheel(event.delta);
                    cx.notify();
                }))
                .child(
                    div()
                        .size_full()
                        .relative()
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .child(
                            // Measures the room for the next draw, which
                            // decides how many bytes go on a line and how
                            // many lines are read.
                            canvas(
                                move |bounds, window, _| {
                                    let style = window.text_style();
                                    let size = style.font_size.to_pixels(window.rem_size());
                                    let text = window.text_system();
                                    let advance = text
                                        .em_advance(text.resolve_font(&style.font()), size)
                                        .map_or(0., f32::from);
                                    let measured = Room {
                                        width: f32::from(bounds.size.width),
                                        height: f32::from(bounds.size.height),
                                        advance,
                                    };
                                    if room.replace(measured) != measured {
                                        window.request_animation_frame();
                                    }
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full(),
                        )
                        .children(lines),
                ),
        )
    }
}
