//! The list of recent folders, drawn over the window.

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
    uniform_list,
};

use crate::{
    app::Estiba,
    places,
    theme::*,
    ui::{clipped, icon, list_item},
};

const WIDTH: f32 = 560.;
const ROWS_SHOWN: usize = 12;
const NAME_W: f32 = 240.;

impl Estiba {
    pub fn render_recent(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(recent) = &self.places.recent else {
            return div().into_any_element();
        };
        let window_width = f32::from(window.viewport_size().width);
        let count = recent.folders.len();

        let list = uniform_list(
            "recent-folders",
            count,
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                let Some(recent) = &this.places.recent else {
                    return Vec::new();
                };
                range
                    .map(|index| {
                        let folder = &recent.folders[index];
                        let on_cursor = index == recent.cursor;
                        let name = places::name_of(folder);
                        let inside = folder
                            .parent()
                            .map(|parent| parent.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        // What the name leaves of the row, in characters
                        // of the smaller text.
                        let name_width = (name.chars().count() as f32 * 7.2).min(NAME_W);
                        let room = ((WIDTH - 98. - name_width) / 6.4) as usize;
                        let group = gpui::SharedString::from(format!("recent-{index}"));
                        let go = folder.clone();
                        let forget = folder.clone();
                        list_item(
                            div()
                                .id(("recent", index))
                                .group(group.clone())
                                .h(px(ROW_H))
                                .px(px(8.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .rounded(px(3.))
                                .cursor_pointer()
                                .when(on_cursor, |row| row.bg(c(BONE)).text_color(c(ON_BONE)))
                                .when(!on_cursor, |row| row.hover(|style| style.bg(c(HOVER))))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.go_to_place(go.clone(), cx);
                                    cx.notify();
                                }))
                                .child(icon(
                                    "icons/folder.svg",
                                    16.,
                                    if on_cursor { ON_BONE } else { TEXT_2 },
                                ))
                                .child(clipped(name).flex_none().max_w(px(NAME_W)))
                                .child(
                                    div().flex_1().min_w_0().flex().justify_end().child(
                                        clipped(places::tail(&inside, room))
                                            .text_size(px(12.))
                                            .text_color(c(if on_cursor {
                                                ON_BONE_2
                                            } else {
                                                TEXT_3
                                            })),
                                    ),
                                )
                                .child(
                                    div()
                                        .id(("forget", index))
                                        .size(px(18.))
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .justify_center()
                                        .rounded(px(3.))
                                        .when(!on_cursor, |button| {
                                            button
                                                .invisible()
                                                .group_hover(group, |style| style.visible())
                                                .hover(|style| style.bg(c(RAISED)))
                                        })
                                        .on_click(cx.listener(
                                            move |this, _: &ClickEvent, _, cx| {
                                                cx.stop_propagation();
                                                this.forget_place(&forget, cx);
                                                cx.notify();
                                            },
                                        ))
                                        .child(icon(
                                            "icons/x.svg",
                                            12.,
                                            if on_cursor { ON_BONE_2 } else { TEXT_2 },
                                        )),
                                ),
                        )
                    })
                    .collect()
            }),
        )
        .track_scroll(&recent.scroll)
        .w_full()
        .h(px(count.min(ROWS_SHOWN) as f32 * ROW_H));

        div()
            .id("recent-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.places.recent = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("recent-panel")
                    .occlude()
                    .absolute()
                    .top(px(TITLE_BAR_H + TOOLBAR_H + 8.))
                    .left(px(((window_width - WIDTH) / 2.).max(8.)))
                    .w(px(WIDTH))
                    .p(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .rounded(px(6.))
                    .bg(c(DECK))
                    .border_1()
                    .border_color(c(LINE_2))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px(px(8.))
                            .pt(px(4.))
                            .pb(px(6.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Recent folders"),
                    )
                    .when(count == 0, |panel| {
                        panel.child(
                            div()
                                .px(px(8.))
                                .pb(px(6.))
                                .text_color(c(TEXT_3))
                                .child("The folders you stop in show up here."),
                        )
                    })
                    .when(count > 0, |panel| panel.child(list)),
            )
            .into_any_element()
    }
}
