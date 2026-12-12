//! The previews that have a module of their own: the bytes of a file, the
//! checksums of one, a picture only Windows decodes, and a document: a page
//! of Markdown, the text of an Office file, the specimen of a font.

use std::{rc::Rc, sync::atomic::Ordering};

use gpui::{
    AnyElement, ClickEvent, Context, Div, FontStyle, FontWeight, HighlightStyle,
    InteractiveElement, IntoElement, ParentElement, ScrollEvent, SharedString, Stateful,
    StatefulInteractiveElement, StrikethroughStyle, Styled, StyledImage, StyledText,
    UnderlineStyle, canvas, div, img, prelude::FluentBuilder, px,
};

use crate::{
    app::Estiba,
    files::{self, Entry, format_size, format_time},
    hex,
    markdown::{self, Block, Marker, Part, Rich},
    preview::{DocKind, DocState, HEX_LINE_H, Hex, PictureState, Room, Sum, SumState},
    theme::*,
    ui::{clipped, icon, meter},
    view_browse::{message, nothing_to_show, whole},
};

/// A stretch of a page with its bold, slanted, code and linked parts.
fn rich_text(rich: &Rich) -> StyledText {
    let highlights = rich.marks.iter().map(|(range, marks)| {
        let has = |mark: u8| marks & mark != 0;
        let style = HighlightStyle {
            font_weight: has(markdown::STRONG).then_some(FontWeight::SEMIBOLD),
            font_style: has(markdown::EMPHASIS).then_some(FontStyle::Italic),
            background_color: has(markdown::CODE).then(|| c(DECK).into()),
            underline: has(markdown::LINK).then(|| UnderlineStyle {
                thickness: px(1.),
                color: Some(c(TEXT_3).into()),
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

/// One block of a page: its room above, its place in a list or a quote, and
/// the heading, paragraph, code, rule or table itself.
fn page_block(block: &Block, first: bool) -> Div {
    let body = match &block.part {
        Part::Heading(level, rich) => {
            let (size, line) = match level {
                1 => (20., 26.),
                2 => (17., 23.),
                3 => (15., 21.),
                _ => (13., 20.),
            };
            div()
                .text_size(px(size))
                .line_height(px(line))
                .font_weight(FontWeight::SEMIBOLD)
                .child(rich_text(rich))
        }
        Part::Paragraph(rich) => div().child(rich_text(rich)),
        Part::Code(code) => div()
            .px(px(10.))
            .py(px(8.))
            .rounded(px(4.))
            .bg(c(DECK))
            .overflow_hidden()
            .font_family(MONO_FONT)
            .text_size(px(12.))
            .line_height(px(18.))
            .children(code.lines().map(|line| {
                div()
                    .h(px(18.))
                    .whitespace_nowrap()
                    .child(SharedString::from(line.to_string()))
            })),
        Part::Rule => div().my(px(4.)).h(px(1.)).bg(c(LINE)),
        Part::Table(rows) => div()
            .flex()
            .flex_col()
            .children(rows.iter().enumerate().map(|(row, cells)| {
                div()
                    .flex()
                    .gap(px(12.))
                    .py(px(4.))
                    .border_b_1()
                    .border_color(c(LINE))
                    .when(row == 0, |row| row.font_weight(FontWeight::SEMIBOLD))
                    .children(
                        cells
                            .iter()
                            .map(|cell| div().flex_1().min_w_0().child(rich_text(cell))),
                    )
            })),
    };
    let above = match (&block.part, block.marker) {
        _ if first => 0.,
        (Part::Heading(1 | 2, _), _) => 18.,
        (Part::Heading(..), _) => 14.,
        (_, Some(_)) => 4.,
        _ => 10.,
    };
    // A quote stands further in and in a quieter colour. It has no bar down
    // its side.
    let inset =
        f32::from(block.depth.saturating_sub(1).min(6)) * 18. + if block.quoted { 14. } else { 0. };
    let marker = match block.marker {
        Some(Marker::Bullet) => div().child("\u{2022}"),
        Some(Marker::Number(number)) => div().child(format!("{number}.")),
        Some(Marker::Task(done)) => div().pt(px(4.)).child(if done {
            icon("icons/check.svg", 12., TEXT_2)
        } else {
            icon("icons/square.svg", 12., TEXT_3)
        }),
        None => div(),
    };
    div()
        .flex()
        .flex_none()
        .mt(px(above))
        .pl(px(inset))
        .when(block.quoted, |row| row.text_color(c(TEXT_2)))
        .when(block.depth > 0, |row| {
            row.child(marker.w(px(24.)).flex_none().text_color(c(TEXT_3)))
        })
        .child(div().flex_1().min_w_0().child(body))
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
    /// The name at the top of the preview. For a file, the button that asks
    /// for its checksums is beside it.
    pub fn preview_title(&self, entry: &Entry, cx: &mut Context<Self>) -> Div {
        let name = div()
            .flex_1()
            .min_w_0()
            .text_size(px(15.))
            .line_height(px(20.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(entry.name.clone());
        div()
            .flex()
            .items_start()
            .gap(px(8.))
            .child(name)
            .children(self.checksum_button(cx))
    }

    /// The button that asks for the checksums of the file under the cursor.
    /// A folder has none, and neither has a file kept in the cloud.
    pub fn checksum_button(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        self.can_checksum().then(|| {
            div()
                .id("preview-checksums")
                .size(px(22.))
                .my(px(-1.))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|style| style.bg(c(RAISED)))
                .child(icon("icons/hash.svg", 14., TEXT_2))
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
                    .w(px(104.))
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
                    line("Checksums").child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(meter(fraction, 48., 4., BONE, METER_TRACK))
                            .child(clipped(format!(
                                "Reading, {} of {}",
                                format_size(read),
                                format_size(sums.size)
                            ))),
                    ),
                )
            }
            SumState::Failed(reason) => {
                lines.child(line("Checksums").child(div().flex_1().min_w_0().child(*reason)))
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
                            .text_size(px(12.))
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
                .with_fallback(|| message("This image could not be decoded.").into_any_element())
                .into_any_element(),
        }
    }

    /// A Markdown file as a page, the text of an Office document, or the
    /// specimen of a font.
    pub fn render_document(
        &self,
        frame: Div,
        title: impl IntoElement,
        entry: &Entry,
        fact_list: impl IntoElement,
        actions: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let document = self.previews.document.as_ref();
        let Some(document) = document.filter(|document| document.path == entry.path) else {
            return frame.into_any_element();
        };
        if let DocState::Failed(reason) = document.state {
            return nothing_to_show(frame, entry, title, reason.into(), fact_list, actions);
        }
        if document.kind == DocKind::Font {
            let room = document.room.clone();
            let picture = match &document.state {
                DocState::Specimen(picture) => Some(picture.clone()),
                _ => None,
            };
            return frame
                .child(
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
                )
                .child(title)
                .child(fact_list)
                .child(actions)
                .into_any_element();
        }
        let (blocks, cut) = match &document.state {
            DocState::Page { blocks, cut } => (blocks.clone(), *cut),
            _ => (Rc::new(Vec::new()), false),
        };
        let kind = match document.kind {
            DocKind::Markdown => "Markdown".to_string(),
            _ => files::kind(entry),
        };
        frame
            .child(title)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap(px(12.))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(c(TEXT_3))
                    .child(clipped(format!(
                        "{kind}, {}, modified {}",
                        format_size(entry.size),
                        format_time(entry.modified)
                    )))
                    .when(cut, |line| {
                        line.child(div().flex_none().child("The start of it"))
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .rounded(px(4.))
                    .bg(c(CHROME))
                    .overflow_hidden()
                    .child(
                        div()
                            .id("document-page")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&document.scroll)
                            .px(px(16.))
                            .py(px(12.))
                            .flex()
                            .flex_col()
                            .line_height(px(20.))
                            .children(
                                blocks
                                    .iter()
                                    .enumerate()
                                    .map(|(index, block)| page_block(block, index == 0)),
                            ),
                    ),
            )
            .children(self.render_checksums(entry, cx))
            .into_any_element()
    }

    /// The bytes of a file as lines of offset, hex and text. Only the lines
    /// that fit are drawn: the wheel and the keys change which.
    pub fn render_hex(
        &self,
        frame: Div,
        title: impl IntoElement,
        entry: &Entry,
        hex: &Hex,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
                    .h(px(HEX_LINE_H))
                    .flex_none()
                    .whitespace_nowrap()
                    .child(text)
            });

        frame
            .child(title)
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(c(TEXT_3))
                    .child(
                        clipped(format!(
                            "{}, {}, modified {}",
                            files::kind(entry),
                            format_size(hex.size),
                            format_time(entry.modified)
                        ))
                        .flex_1(),
                    )
                    // Under a kilobyte the size on the left is already exact.
                    .when(hex.size >= 1024, |line| {
                        line.child(
                            div()
                                .flex_none()
                                .child(files::plural(hex.size, "byte", "bytes")),
                        )
                    }),
            )
            .child(
                div()
                    .id("hex-preview")
                    .flex_1()
                    .min_h_0()
                    .py(px(8.))
                    .px(px(10.))
                    .rounded(px(4.))
                    .bg(c(CHROME))
                    .font_family(MONO_FONT)
                    .text_size(px(12.))
                    .line_height(px(HEX_LINE_H))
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
            .children(self.render_checksums(entry, cx))
            .into_any_element()
    }
}
