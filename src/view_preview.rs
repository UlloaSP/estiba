//! The previews that have a module of their own: the bytes of a file.

use gpui::{
    AnyElement, Context, Div, HighlightStyle, InteractiveElement, IntoElement, ParentElement,
    ScrollEvent, Styled, StyledText, canvas, div, prelude::FluentBuilder, px,
};

use crate::{
    app::Estiba,
    files::{self, Entry, format_size, format_time},
    hex,
    preview::{HEX_LINE_H, Hex, Room},
    theme::*,
    ui::clipped,
};

impl Estiba {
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
            .into_any_element()
    }
}
