//! The list of every command, drawn over the window.

use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, uniform_list,
};

use crate::{
    app::Estiba,
    lang::t,
    theme::*,
    ui::{PICKER_ROWS, clipped, icon, list_item, picker, rows_shown},
};

impl Estiba {
    pub fn render_palette(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(palette) = &self.palette else {
            return div().into_any_element();
        };
        let window_width = f32::from(window.viewport_size().width);
        let fit = rows_shown(f32::from(window.viewport_size().height), PICKER_ROWS);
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
                        let asking = on_cursor && palette.asking;
                        let changed = this.keys.changed(command);
                        let keys = if asking {
                            t("Press a key").to_string()
                        } else {
                            this.keys_shown(command)
                        };
                        let quiet = if on_cursor { ON_BONE_2 } else { TEXT_3 };
                        list_item(
                            div()
                                .id(("command", index))
                                .cursor_pointer()
                                .h(px(row_h()))
                                .px(px(8.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .rounded(px(3.))
                                .cursor_pointer()
                                .when(on_cursor, |row| row.bg(c(BONE)).text_color(c(ON_BONE)))
                                .when(!on_cursor, |row| row.hover(|style| style.bg(c(HOVER))))
                                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                    this.run_from_palette(index, window, cx);
                                    cx.notify();
                                }))
                                .child(clipped(crate::lang::t(command.name)).flex_1())
                                // The keys are a button: a press asks for one.
                                .child(
                                    div()
                                        .id(("command-keys", index))
                                        .h(scaled(18.))
                                        .min_w(scaled(18.))
                                        .px(px(4.))
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .justify_end()
                                        .rounded(px(3.))
                                        .font_family(MONO_FONT)
                                        .text_size(scaled(11.))
                                        .text_color(c(if asking { ON_BONE } else { quiet }))
                                        .when(!on_cursor, |keys| {
                                            keys.cursor_pointer().hover(|style| style.bg(c(RAISED)))
                                        })
                                        .on_click(cx.listener(
                                            move |this, _: &ClickEvent, _, cx| {
                                                cx.stop_propagation();
                                                this.ask_for_key(index);
                                                cx.notify();
                                            },
                                        ))
                                        .child(keys),
                                )
                                .child(
                                    div()
                                        .id(("command-own-keys", index))
                                        .size(scaled(18.))
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .justify_center()
                                        .rounded(px(3.))
                                        .when(!changed, |button| button.invisible())
                                        .when(changed && !on_cursor, |button| {
                                            button
                                                .cursor_pointer()
                                                .hover(|style| style.bg(c(RAISED)))
                                        })
                                        .on_click(cx.listener(
                                            move |this, _: &ClickEvent, _, cx| {
                                                cx.stop_propagation();
                                                if changed {
                                                    this.own_keys_again(index, cx);
                                                }
                                                cx.notify();
                                            },
                                        ))
                                        .child(icon("icons/rotate-ccw.svg", 12., quiet)),
                                ),
                        )
                    })
                    .collect()
            }),
        )
        .track_scroll(&palette.scroll)
        .w_full()
        .h(px(count.min(fit) as f32 * row_h()));

        let says: Option<SharedString> =
            if palette.asking {
                Some(
                t("Press the key this command should have, or one it has to take that one away. \
                 Esc leaves its keys as they are.")
                    .into(),
            )
            } else if let Some(note) = &palette.note {
                Some(note.clone().into())
            } else {
                (count == 0).then(|| t("No command here has that in its name.").into())
            };
        picker(
            "commands",
            window_width,
            &palette.query,
            t("Run a command: type part of its name or its key"),
            says,
            rows,
            cx.listener(|this, _, _, cx| {
                this.palette = None;
                cx.notify();
            }),
        )
        .into_any_element()
    }
}
