//! The list of folders to go to, drawn over the window.

use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, MouseButton, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, uniform_list,
};

use crate::{
    app::Estiba,
    jump::PlaceKind,
    places,
    theme::*,
    ui::{clipped, editing, icon, list_item},
};

const WIDTH: f32 = 560.;
const ROWS_SHOWN: usize = 12;
const NAME_W: f32 = 240.;

impl Estiba {
    pub fn render_places(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(list) = &self.places.list else {
            return div().into_any_element();
        };
        let window_width = f32::from(window.viewport_size().width);
        let count = list.places.len();

        let rows = uniform_list(
            "places",
            count,
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                let Some(list) = &this.places.list else {
                    return Vec::new();
                };
                range
                    .map(|index| {
                        let place = &list.places[index];
                        let on_cursor = index == list.cursor;
                        let name = place.label.clone();
                        let inside = place
                            .path
                            .parent()
                            .map(|parent| parent.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        let stays = place.kind == PlaceKind::Fixed;
                        // What the name leaves of the row, in characters
                        // of the smaller text.
                        let name_width = (name.chars().count() as f32 * 7.2).min(NAME_W);
                        let room = ((WIDTH - 98. - name_width) / 6.4) as usize;
                        let group = gpui::SharedString::from(format!("place-{index}"));
                        let go = place.path.clone();
                        list_item(
                            div()
                                .id(("place", index))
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
                                    place.icon,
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
                                        .when(stays, |button| button.invisible())
                                        .when(!stays && !on_cursor, |button| {
                                            button
                                                .invisible()
                                                .group_hover(group, |style| style.visible())
                                                .hover(|style| style.bg(c(RAISED)))
                                        })
                                        .on_click(cx.listener(
                                            move |this, _: &ClickEvent, _, cx| {
                                                cx.stop_propagation();
                                                if !stays {
                                                    this.forget_place(index, cx);
                                                }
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
        .track_scroll(&list.scroll)
        .w_full()
        .h(px(count.min(ROWS_SHOWN) as f32 * ROW_H));

        div()
            .id("places-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.places.list = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("places-panel")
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
                            .h(px(30.))
                            .mb(px(6.))
                            .px(px(8.))
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(6.))
                            .rounded(px(4.))
                            .bg(c(HOLD))
                            .border_1()
                            .border_color(c(BONE))
                            .child(icon("icons/search.svg", 14., TEXT_3))
                            .child(if list.query.is_empty() {
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .child(div().w(px(1.)).h(px(16.)).flex_none().bg(c(BONE)))
                                    .child(
                                        clipped("Go to a folder: type part of its name")
                                            .text_color(c(TEXT_3)),
                                    )
                            } else {
                                editing(&list.query, list.query.len(), None)
                            }),
                    )
                    .when(count == 0, |panel| {
                        panel.child(
                            div()
                                .px(px(8.))
                                .pb(px(4.))
                                .text_color(c(TEXT_3))
                                .child("No folder you have been in has that in its name."),
                        )
                    })
                    .child(rows),
            )
            .into_any_element()
    }
}
