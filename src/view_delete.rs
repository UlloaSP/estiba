//! Deletion list: review what is marked, then recycle or delete for good.

use gpui::{
    ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px, relative, uniform_list,
};

use crate::{
    app::Estiba,
    files::{self, format_size, format_time},
    theme::*,
    ui::{ButtonKind, button, clipped, icon, keycap, list_item},
};

impl Estiba {
    pub fn render_deletion(&self, cx: &mut Context<Self>) -> impl IntoElement {
        if self.marks.is_empty() {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(18.))
                        .line_height(px(24.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Nothing is marked for deletion"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_color(c(TEXT_2))
                        .child("Press")
                        .child(keycap("M"))
                        .child("on any file or folder to add it here."),
                )
                .into_any_element();
        }

        let header = div()
            .h(px(28.))
            .px(px(16.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .border_b_1()
            .border_color(c(LINE))
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(c(TEXT_3))
            .child(div().w(px(16.)).flex_none())
            .child(div().flex_1().child("Name"))
            .child(div().w(px(140.)).flex_none().child("Modified"))
            .child(
                div()
                    .w(px(72.))
                    .flex_none()
                    .flex()
                    .justify_end()
                    .child("Size"),
            )
            .child(div().w(px(22.)).flex_none());

        let list = uniform_list(
            "deletion-list",
            self.marks.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|index| {
                        let mark = &this.marks[index];
                        let cursor = index == this.deletion_cursor;
                        let location = mark
                            .path
                            .parent()
                            .map(|parent| parent.display().to_string())
                            .unwrap_or_default();
                        let note = if mark.is_dir {
                            match mark.size {
                                Some(_) => format!(
                                    "Folder, {}",
                                    files::plural(mark.files, "file", "files")
                                ),
                                None => "Folder, measuring\u{2026}".to_string(),
                            }
                        } else {
                            String::new()
                        };
                        let category = Category::from_name(&mark.name);

                        list_item(
                            div()
                                .id(("mark", index))
                                .h(px(44.))
                                .mx(px(4.))
                                .px(px(12.))
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .rounded(px(3.))
                                .when(cursor, |row| row.bg(c(TRAIL)))
                                .when(!cursor, |row| row.hover(|style| style.bg(c(HOVER))))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.deletion_cursor = index;
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .id(("keep", index))
                                        .size(px(16.))
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .justify_center()
                                        .rounded(px(3.))
                                        .border_1()
                                        .cursor_pointer()
                                        .map(|checkbox| {
                                            if mark.keep {
                                                checkbox
                                                    .bg(c(BONE))
                                                    .border_color(c(BONE))
                                                    .child(icon("icons/check.svg", 12., ON_BONE))
                                            } else {
                                                checkbox.border_color(c(LINE_2))
                                            }
                                        })
                                        .on_click(cx.listener(
                                            move |this, _: &ClickEvent, _, cx| {
                                                cx.stop_propagation();
                                                this.deletion_cursor = index;
                                                if let Some(mark) = this.marks.get_mut(index) {
                                                    mark.keep = !mark.keep;
                                                }
                                                cx.notify();
                                            },
                                        )),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .gap(px(10.))
                                        .when(!mark.keep, |cell| cell.opacity(0.5))
                                        .child(if mark.is_dir {
                                            icon("icons/folder.svg", 16., TEXT_2)
                                        } else {
                                            icon(category.icon(), 16., category.color())
                                        })
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_col()
                                                .child(clipped(mark.name.clone()))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .gap(px(10.))
                                                        .text_size(px(12.))
                                                        .line_height(px(16.))
                                                        .text_color(c(TEXT_3))
                                                        .when(!note.is_empty(), |line| {
                                                            line.child(
                                                                div()
                                                                    .flex_none()
                                                                    .text_color(c(TEXT_2))
                                                                    .child(note),
                                                            )
                                                        })
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .overflow_hidden()
                                                                .whitespace_nowrap()
                                                                .text_ellipsis_start()
                                                                .child(location),
                                                        ),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .w(px(140.))
                                                .flex_none()
                                                .text_size(px(12.))
                                                .text_color(c(TEXT_2))
                                                .child(format_time(mark.modified)),
                                        )
                                        .child(
                                            div()
                                                .w(px(72.))
                                                .flex_none()
                                                .flex()
                                                .justify_end()
                                                .text_color(c(DANGER))
                                                .when(!mark.keep, |size| {
                                                    size.line_through().text_color(c(TEXT_2))
                                                })
                                                .child(match mark.size {
                                                    Some(size) => format_size(size),
                                                    None => "\u{2026}".to_string(),
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .id(("unmark", index))
                                        .size(px(22.))
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .justify_center()
                                        .rounded(px(3.))
                                        .cursor_pointer()
                                        .hover(|style| style.bg(c(RAISED)))
                                        .on_click(cx.listener(
                                            move |this, _: &ClickEvent, _, cx| {
                                                cx.stop_propagation();
                                                if index < this.marks.len() {
                                                    this.marks.remove(index);
                                                    this.rebuild_mark_index();
                                                }
                                                cx.notify();
                                            },
                                        ))
                                        .child(icon("icons/x.svg", 14., TEXT_3)),
                                ),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.deletion_scroll)
        .flex_1()
        .min_h_0();

        div()
            .size_full()
            .flex()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(header)
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .py(px(4.))
                            .flex()
                            .flex_col()
                            .child(list),
                    ),
            )
            .child(self.render_deletion_summary(cx))
            .into_any_element()
    }

    fn render_deletion_summary(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let total = self.marked_total();
        let kept = self.marks.iter().filter(|mark| mark.keep).count();
        let measuring = self
            .marks
            .iter()
            .any(|mark| mark.keep && mark.size.is_none());
        let drive = self.marks.first().and_then(|mark| {
            self.drives
                .iter()
                .find(|drive| mark.path.starts_with(&drive.root))
        });
        let busy = self.deleting || kept == 0;

        let fact = |label: &'static str, value: String| {
            div()
                .flex()
                .justify_between()
                .child(div().text_color(c(TEXT_3)).child(label))
                .child(value)
        };

        div()
            .w(px(340.))
            .h_full()
            .p(px(20.))
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(14.))
            .bg(c(DECK))
            .border_l_1()
            .border_color(c(LINE))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(28.))
                            .line_height(px(31.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format_size(total)),
                    )
                    .child(div().text_color(c(TEXT_2)).child(if measuring {
                        format!(
                            "to free in {}, still measuring",
                            files::plural(kept as u64, "item", "items")
                        )
                    } else {
                        format!("to free in {}", files::plural(kept as u64, "item", "items"))
                    })),
            )
            .when_some(drive, |panel, drive| {
                let used = drive.used();
                let marked = total.min(used);
                let whole = drive.total.max(1) as f32;
                panel
                    .child(
                        div()
                            .h(px(10.))
                            .w_full()
                            .flex()
                            .gap(px(1.))
                            .rounded(px(2.))
                            .overflow_hidden()
                            .bg(c(METER_TRACK))
                            .child(
                                div()
                                    .h_full()
                                    .w(relative((used - marked) as f32 / whole))
                                    .bg(c(FOLDER_METER)),
                            )
                            .child(
                                div()
                                    .h_full()
                                    .min_w(px(2.))
                                    .w(relative(marked as f32 / whole))
                                    .bg(c(DANGER)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(fact(
                                "Used now",
                                format!("{} on {}:", format_size(used), drive.letter),
                            ))
                            .child(fact("Free now", format_size(drive.free)))
                            .child(fact(
                                "Free after deleting",
                                format_size(drive.free + marked),
                            )),
                    )
            })
            .child(
                div()
                    .pt(px(4.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        button("recycle", "Move to Recycle Bin", ButtonKind::Primary, false)
                            .w_full()
                            .when(busy, |button| button.opacity(0.45))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.recycle_list(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        button(
                            "delete-permanently",
                            "Delete permanently",
                            ButtonKind::DangerOutline,
                            false,
                        )
                        .w_full()
                        .when(busy, |button| button.opacity(0.45))
                        .on_click(cx.listener(
                            |this, _: &ClickEvent, _, cx| {
                                this.ask_permanent_delete_of_list();
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(c(TEXT_3))
                    .child(
                        "Moving to the Recycle Bin frees the space only after you empty the bin.",
                    ),
            )
    }
}
