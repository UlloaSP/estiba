//! The list of folders to go to, drawn over the window.

use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, uniform_list,
};

use crate::{
    app::Estiba,
    jump::PlaceKind,
    lang::t,
    places,
    theme::*,
    ui::{PICKER_ROWS, PICKER_W, clipped, icon, list_item, picker, rows_shown},
};

const NAME_W: f32 = 240.;

impl Estiba {
    pub fn render_places(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(list) = &self.places.list else {
            return div().into_any_element();
        };
        let window_width = f32::from(window.viewport_size().width);
        let fit = rows_shown(f32::from(window.viewport_size().height), PICKER_ROWS);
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
                        let room = ((PICKER_W - 98. - name_width) / 6.4) as usize;
                        let group = gpui::SharedString::from(format!("place-{index}"));
                        let go = place.path.clone();
                        let is_file = place.kind == PlaceKind::File;
                        list_item(
                            div()
                                .id(("place", index))
                                .cursor_pointer()
                                .group(group.clone())
                                .h(px(row_h()))
                                .px(px(8.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .rounded(px(3.))
                                .cursor_pointer()
                                .when(on_cursor, |row| row.bg(c(BONE)).text_color(c(ON_BONE)))
                                .when(!on_cursor, |row| row.hover(|style| style.bg(c(HOVER))))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    if is_file {
                                        this.show_pinned_file(go.clone(), cx);
                                    } else {
                                        this.go_to_place(go.clone(), cx);
                                    }
                                    cx.notify();
                                }))
                                .child(icon(
                                    place.icon,
                                    16.,
                                    if on_cursor { ON_BONE } else { TEXT_2 },
                                ))
                                .child(clipped(name).flex_none().max_w(scaled(NAME_W)))
                                .child(
                                    div().flex_1().min_w_0().flex().justify_end().child(
                                        clipped(places::tail(&inside, room))
                                            .text_size(scaled(12.))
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
                                        .size(scaled(18.))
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
                                                .cursor_pointer()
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
        .h(px(count.min(fit) as f32 * row_h()));

        picker(
            "places",
            window_width,
            &list.query,
            t("Go to a folder: type part of its name"),
            (count == 0).then(|| t("No folder you have been in has that in its name.").into()),
            rows,
            cx.listener(|this, _, _, cx| {
                this.places.list = None;
                cx.notify();
            }),
        )
        .into_any_element()
    }
}
