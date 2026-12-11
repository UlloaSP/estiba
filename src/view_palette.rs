//! The list of every command, drawn over the window.

use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, uniform_list,
};

use crate::{
    app::Estiba,
    commands,
    theme::*,
    ui::{PICKER_ROWS, clipped, list_item, picker},
};

impl Estiba {
    pub fn render_palette(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(palette) = &self.palette else {
            return div().into_any_element();
        };
        let window_width = f32::from(window.viewport_size().width);
        let count = palette.rows.len();

        let rows = uniform_list(
            "commands",
            count,
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                let Some(palette) = &this.palette else {
                    return Vec::new();
                };
                range
                    .map(|index| {
                        let command = palette.rows[index];
                        let on_cursor = index == palette.cursor;
                        list_item(
                            div()
                                .id(("command", index))
                                .h(px(ROW_H))
                                .px(px(8.))
                                .flex()
                                .items_center()
                                .gap(px(16.))
                                .rounded(px(3.))
                                .cursor_pointer()
                                .when(on_cursor, |row| row.bg(c(BONE)).text_color(c(ON_BONE)))
                                .when(!on_cursor, |row| row.hover(|style| style.bg(c(HOVER))))
                                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                    this.run_from_palette(index, window, cx);
                                    cx.notify();
                                }))
                                .child(clipped(command.name).flex_1())
                                .child(
                                    div()
                                        .flex_none()
                                        .font_family(MONO_FONT)
                                        .text_size(px(11.))
                                        .text_color(c(if on_cursor { ON_BONE_2 } else { TEXT_3 }))
                                        .child(commands::labels(command.keys)),
                                ),
                        )
                    })
                    .collect()
            }),
        )
        .track_scroll(&palette.scroll)
        .w_full()
        .h(px(count.min(PICKER_ROWS) as f32 * ROW_H));

        picker(
            "commands",
            window_width,
            &palette.query,
            "Run a command: type part of its name or its key",
            (count == 0).then_some("No command here has that in its name."),
            rows,
            cx.listener(|this, _, _, cx| {
                this.palette = None;
                cx.notify();
            }),
        )
        .into_any_element()
    }
}
