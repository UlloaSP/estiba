//! Drawing the settings dialog.

use gpui::{
    ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};

use crate::{
    app::Estiba,
    lang::t,
    settings_dialog::{Row, rows},
    theme::*,
    ui::{ButtonKind, button, hint},
};

impl Estiba {
    /// One row for each setting, with the values to choose from on its
    /// right. Opened with Ctrl+comma or from the cog in the title bar.
    pub fn render_settings(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = rows(&self.choices);
        // A row is as tall as drawn unless the window is too short for all
        // of them: the title, the explanation and the keys take the rest.
        let around = 76. * text_scale() + 92.;
        let room = f32::from(window.viewport_size().height) - around;
        let line = (40. * text_scale()).min(room / rows.len() as f32);
        let cursor = self.settings_dialog.unwrap_or(0).min(rows.len() - 1);
        let choose = |row: Row, value: usize| {
            cx.listener(move |this, _: &ClickEvent, _, cx| {
                if row.is_button() {
                    this.press_setting(row, cx);
                } else {
                    this.choose_setting(row, value, cx);
                }
                cx.notify();
            })
        };

        let lines = rows.iter().enumerate().map(|(index, &row)| {
            let focused = index == cursor;
            let now = self.setting_now(row);
            let values = row.values();
            let control = if row.is_button() {
                let (note, label) = self.setting_button(row);
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        // A path keeps its end, which is what tells two apart.
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .flex()
                            .justify_end()
                            .child(
                                div()
                                    .flex_none()
                                    .whitespace_nowrap()
                                    .text_color(c(TEXT_2))
                                    .when(row == Row::StartFolder, |note| {
                                        note.font_family(MONO_FONT).text_size(scaled(12.))
                                    })
                                    .child(note),
                            ),
                    )
                    .when_some(label, |control, label| {
                        control.child(
                            button("setting-button", label, ButtonKind::Plain, focused)
                                .on_click(choose(row, 0)),
                        )
                    })
            } else {
                div()
                    .p(px(2.))
                    .flex()
                    .flex_none()
                    .gap(px(2.))
                    .rounded(px(4.))
                    .bg(c(HOLD))
                    .border_1()
                    .border_color(c(LINE))
                    .children(values.iter().enumerate().map(|(value, &label)| {
                        let on = value == now;
                        div()
                            .id((row.label(), value))
                            .cursor_pointer()
                            .h(scaled(24.))
                            .px(px(10.))
                            .flex()
                            .items_center()
                            .rounded(px(3.))
                            .cursor_pointer()
                            .border_1()
                            .border_color(c(if on && focused {
                                BONE
                            } else if on {
                                RAISED
                            } else {
                                HOLD
                            }))
                            .text_color(c(if on { TEXT } else { TEXT_2 }))
                            .when(on, |segment| segment.bg(c(RAISED)))
                            .when(!on, |segment| segment.hover(|style| style.bg(c(HOVER))))
                            .on_click(choose(row, value))
                            .child(label)
                    }))
            };
            div()
                .id(("setting", index))
                .cursor_pointer()
                .h(px(line))
                .px(px(10.))
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .gap(px(16.))
                .rounded(px(4.))
                .when(focused, |line| line.bg(c(HOVER)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.settings_dialog = Some(index);
                        cx.notify();
                    }),
                )
                .child(div().flex_none().child(row.label()))
                .child(control)
        });
        let explanation = rows[cursor].explanation(self.setting_now(rows[cursor]));

        div()
            .id("settings-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(scrim())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.settings_dialog = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("settings")
                    .occlude()
                    .w(scaled(520.))
                    .px(px(10.))
                    .py(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .rounded(px(6.))
                    .bg(c(DECK))
                    .border_1()
                    .border_color(c(LINE_2))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px(px(10.))
                            .text_size(scaled(17.))
                            .line_height(scaled(22.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t("Settings")),
                    )
                    .child(div().flex().flex_col().children(lines))
                    .child(
                        // Two lines, so that the dialog keeps its height from
                        // one row to the next.
                        div()
                            .h(scaled(36.))
                            .px(px(10.))
                            .text_color(c(TEXT_2))
                            .child(explanation),
                    )
                    .child(
                        div()
                            .pt(px(2.))
                            .px(px(10.))
                            .flex()
                            .items_center()
                            .gap(px(14.))
                            .text_size(scaled(12.))
                            .child(hint("\u{2191} \u{2193}", t("Setting")))
                            .child(hint("\u{2190} \u{2192}", t("Change")))
                            .child(hint("Esc", t("Close"))),
                    ),
            )
    }
}
