//! The places that are not folders on disk, drawn: the Recycle Bin as a
//! list, the head over it, and its entry in the rail.

use gpui::{
    AnyElement, ClickEvent, Context, Div, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px, uniform_list,
};

use crate::{
    app::{Estiba, Mode},
    files::{self, SortKey, format_size, format_time},
    lang::{t, tc},
    special,
    theme::*,
    ui::{clipped, icon},
    view_shell::share_meter,
};

/// Text that keeps its end in view when it does not fit: the end is what
/// tells two paths apart. It starts at the left while it fits.
pub fn tail(text: String) -> Div {
    div().min_w_0().flex().child(
        div()
            .min_w_0()
            .flex()
            .justify_end()
            .overflow_hidden()
            .child(div().flex_none().whitespace_nowrap().child(text)),
    )
}

impl Estiba {
    /// The Recycle Bin in the rail, with how much it holds.
    pub fn render_bin_door(&self, narrow: bool, cx: &Context<Self>) -> impl IntoElement {
        let current = self.mode == Mode::Browse && self.in_bin();
        let held = self.special.bin.total.filter(|&(_, items)| items > 0);
        div()
            .id("bin-door")
            .mx(px(4.))
            .px(px(8.))
            .h(px(row_h()))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .rounded(px(3.))
            .cursor_pointer()
            .when(narrow, |row| row.justify_center())
            .when(current, |row| row.bg(c(TRAIL)))
            .when(!current, |row| row.hover(|style| style.bg(c(HOVER))))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.mode = Mode::Browse;
                this.navigate(special::bin(), None);
                cx.notify();
            }))
            .child(icon("icons/trash-2.svg", 16., TEXT_2))
            .when(!narrow, |row| {
                row.child(clipped(tc!("Recycle Bin", "the rail")).flex_1())
                    .when_some(held, |row, (bytes, _)| {
                        row.child(
                            div()
                                .flex_none()
                                .text_size(scaled(12.))
                                .line_height(scaled(16.))
                                .text_color(c(TEXT_2))
                                .child(format_size(bytes)),
                        )
                    })
            })
    }

    /// The head over the Recycle Bin: its orders, each over its column, and
    /// the buttons of the pane.
    pub fn bin_head(&self, head: Div, buttons: Div, width: f32, cx: &mut Context<Self>) -> Div {
        let over = |width: f32| div().w(px(width)).flex().flex_none();
        head.gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .child(self.sort_head(SortKey::Name, t("Name"), cx))
                    .child(div().flex_1())
                    .child(buttons),
            )
            .when(width >= detail_type_from(), |head| {
                head.child(div().flex_1().min_w_0().pl(px(6.)).child(t("Deleted from")))
            })
            .when(width >= detail_date_from(), |head| {
                head.child(over(detail_date_w()).child(self.sort_head(
                    SortKey::Date,
                    t("Deleted"),
                    cx,
                )))
            })
            .child(over(detail_size_w()).justify_end().child(self.sort_head(
                SortKey::Size,
                t("Size"),
                cx,
            )))
    }

    /// The Recycle Bin as a list: each item with the folder it was deleted
    /// from, when, and its size.
    pub fn bin_list(&self, left: bool, cx: &mut Context<Self>) -> AnyElement {
        let (tab, _) = self.pane(left);
        let width = self.pane_width(left);
        let (with_from, with_date) = (width >= detail_type_from(), width >= detail_date_from());
        uniform_list(
            if left {
                "bin-list-left"
            } else {
                "bin-list-right"
            },
            tab.view.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let (tab, with_keys) = this.pane(left);
                let typing = this.input.is_some();
                let entries = tab.entries.clone();
                range
                    .filter(|&position| position < tab.view.len())
                    .map(|position| {
                        let index = tab.view[position];
                        let entry = &entries[index];
                        let cursor = position == tab.cursor;
                        let on_bone = cursor && with_keys && !typing;
                        let selected = tab.selected.contains(&entry.path);
                        let from = this
                            .special
                            .bin
                            .item(&entry.path)
                            .map(|item| item.from.display().to_string())
                            .unwrap_or_default();
                        let quiet = if on_bone { ON_BONE_2 } else { TEXT_2 };
                        let small = |cell: Div| {
                            cell.text_size(scaled(12.))
                                .line_height(scaled(16.))
                                .text_color(c(quiet))
                        };
                        let fill = if entry.is_dir {
                            FOLDER_METER
                        } else {
                            entry.category.color()
                        };
                        let row = div()
                            .h(px(row_h()))
                            .mx(px(4.))
                            .pl(px(4.))
                            .pr(px(10.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .rounded(px(3.))
                            .map(|row| match (on_bone, cursor, selected) {
                                (true, _, true) => {
                                    row.bg(c(BONE)).border_2().border_color(c(SELECT_2))
                                }
                                (true, _, false) => row.bg(c(BONE)),
                                (_, _, true) => row.bg(c(SELECT)),
                                (_, true, false) => row.bg(c(TRAIL)),
                                _ => row.hover(|style| style.bg(c(HOVER))),
                            })
                            .cursor_pointer()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(div().w(scaled(12.)).flex_none())
                                    .child(icon(
                                        if entry.is_dir {
                                            "icons/folder.svg"
                                        } else {
                                            entry.category.icon()
                                        },
                                        16.,
                                        match (on_bone, entry.is_dir) {
                                            (true, _) => ON_BONE,
                                            (false, true) => TEXT_2,
                                            (false, false) => entry.category.color(),
                                        },
                                    ))
                                    .child(
                                        clipped(entry.name.clone())
                                            .flex_1()
                                            .text_color(c(if on_bone { ON_BONE } else { TEXT })),
                                    ),
                            )
                            .when(with_from, |row| {
                                row.child(small(tail(from)).flex_1().pl(px(6.)))
                            })
                            .when(with_date, |row| {
                                row.child(
                                    small(clipped(format_time(entry.modified)))
                                        .w(px(detail_date_w()))
                                        .pl(px(12.))
                                        .flex_none(),
                                )
                            })
                            .child(share_meter(
                                Some(entry.size),
                                tab.folder_total,
                                fill,
                                on_bone,
                            ))
                            .child(
                                small(div())
                                    .w(scaled(64.))
                                    .flex_none()
                                    .flex()
                                    .justify_end()
                                    .child(format_size(entry.size)),
                            );
                        Self::entry_target(left, position, entry.path.clone(), cx).child(row)
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&tab.scroll)
        .size_full()
        .into_any_element()
    }

    /// What the preview says of an item of the Recycle Bin, after its type.
    pub fn bin_facts(&self, id: &std::path::Path) -> Vec<(&'static str, String)> {
        let Some(item) = self.special.bin.item(id) else {
            return Vec::new();
        };
        vec![
            (t("Deleted from"), item.from.display().to_string()),
            (t("Deleted"), files::format_time(Some(item.deleted))),
        ]
    }
}
