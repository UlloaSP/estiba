//! Deletion list: review what is marked, then recycle or delete for good.

use gpui::{
    ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px, relative, uniform_list,
};

use crate::{
    app::{Checked, Estiba},
    caution::Caution,
    cleanup::{Page, name_of},
    files::{format_size, format_time},
    lang::{t, tf, tn},
    theme::*,
    ui::{ButtonKind, button, clipped, icon, keycap, list_item},
};

/// How many warnings the dialog spells out before it counts the rest.
const WARNINGS_SHOWN: usize = 4;

impl Estiba {
    pub fn render_deletion(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.cleanup.page {
            Page::Marked => self.render_marked(cx).into_any_element(),
            Page::Suggestions => self.render_suggestions(cx).into_any_element(),
            Page::Duplicates => self.render_dupes(cx),
            Page::Windows => self.render_held(cx).into_any_element(),
            Page::Log => self.render_log(cx).into_any_element(),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.render_pages(cx))
            .child(div().flex_1().min_h_0().flex().child(body))
    }

    fn render_marked(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
                        .text_size(scaled(18.))
                        .line_height(scaled(24.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t("Nothing is marked for deletion")),
                )
                .child(with_key(
                    t("Press {} on any file or folder to add it here."),
                    self.first_key("browse.mark"),
                ))
                .child(with_key(
                    t("Press {} to see what a scan suggests clearing."),
                    self.first_key("list.next-page"),
                ))
                .into_any_element();
        }

        // The smallest window with larger text has no room for the date
        // beside the name.
        let dated = !tight(self.width);
        let header = div()
            .h(scaled(28.))
            .px(px(16.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .border_b_1()
            .border_color(c(LINE))
            .text_size(scaled(12.))
            .line_height(scaled(16.))
            .text_color(c(TEXT_3))
            .child(div().w(scaled(16.)).flex_none())
            .child(div().flex_1().child(t("Name")))
            .when(dated, |header| {
                header.child(div().w(scaled(140.)).flex_none().child(t("Modified")))
            })
            .child(
                div()
                    .w(scaled(72.))
                    .flex_none()
                    .flex()
                    .justify_end()
                    .child(t("Size")),
            )
            .child(div().w(scaled(22.)).flex_none());

        let list = uniform_list(
            "deletion-list",
            self.marks.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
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
                                Some(_) => {
                                    tn!(mark.files, "Folder, {} file", "Folder, {} files")
                                }
                                None => t("Folder, measuring\u{2026}").to_string(),
                            }
                        } else {
                            String::new()
                        };
                        let warning = mark
                            .cautions
                            .iter()
                            .map(Caution::note)
                            .collect::<Vec<_>>()
                            .join(" \u{b7} ");
                        let category = Category::from_name(&mark.name);

                        list_item(
                            div()
                                .id(("mark", index))
                                .h(scaled(44.))
                                .mx(px(4.))
                                .px(px(12.))
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .rounded(px(3.))
                                .when(cursor, |row| row.bg(c(TRAIL)))
                                .cursor_pointer()
                                .when(!cursor, |row| row.hover(|style| style.bg(c(HOVER))))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.deletion_cursor = index;
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .id(("keep", index))
                                        .size(scaled(16.))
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
                                                        .text_size(scaled(12.))
                                                        .line_height(scaled(16.))
                                                        .text_color(c(TEXT_3))
                                                        .when(!note.is_empty(), |line| {
                                                            line.child(
                                                                div()
                                                                    .flex_none()
                                                                    .text_color(c(TEXT_2))
                                                                    .child(note),
                                                            )
                                                        })
                                                        .when(!warning.is_empty(), |line| {
                                                            line.child(
                                                                div()
                                                                    .min_w_0()
                                                                    .max_w(scaled(380.))
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap(px(4.))
                                                                    .text_color(c(TEXT))
                                                                    .child(icon(
                                                                        "icons/triangle-alert.svg",
                                                                        12.,
                                                                        TEXT,
                                                                    ))
                                                                    .child(clipped(warning)),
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
                                        .when(dated, |cell| {
                                            cell.child(
                                                div()
                                                    .w(scaled(140.))
                                                    .flex_none()
                                                    .text_size(scaled(12.))
                                                    .text_color(c(TEXT_2))
                                                    .child(format_time(mark.modified)),
                                            )
                                        })
                                        .child(
                                            div()
                                                .w(scaled(72.))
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
                                        .size(scaled(22.))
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
        let warned = self
            .marks
            .iter()
            .filter(|mark| mark.keep && !mark.cautions.is_empty())
            .count();

        let fact = |label: &'static str, value: String| {
            div()
                .flex()
                .justify_between()
                .child(div().text_color(c(TEXT_3)).child(label))
                .child(value)
        };

        div()
            .w(px(summary_w(self.width)))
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
                            .text_size(scaled(28.))
                            .line_height(scaled(31.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format_size(total)),
                    )
                    .child(div().text_color(c(TEXT_2)).child(if measuring {
                        tn!(
                            kept as u64,
                            "to free in {} item, still measuring",
                            "to free in {} items, still measuring"
                        )
                    } else {
                        tn!(kept as u64, "to free in {} item", "to free in {} items")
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
                                t("Used now"),
                                tf!("{} on {}:", format_size(used), drive.letter),
                            ))
                            .child(fact(t("Free now"), format_size(drive.free)))
                            .child(fact(
                                t("Free after deleting"),
                                format_size(drive.free + marked),
                            )),
                    )
            })
            .when(warned > 0, |panel| {
                panel.child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(
                            div()
                                .pt(px(2.))
                                .child(icon("icons/triangle-alert.svg", 14., TEXT)),
                        )
                        .child(div().flex_1().min_w_0().child(tn!(
                            warned as u64,
                            "{} item carries a warning. The note under each name says why.",
                            "{} items carry a warning. The note under each name says why."
                        ))),
                )
            })
            .child(
                div()
                    .pt(px(4.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        button(
                            "recycle",
                            t("Move to Recycle Bin"),
                            ButtonKind::Primary,
                            false,
                        )
                        .w_full()
                        .when(busy, |button| button.opacity(0.45))
                        .on_click(cx.listener(
                            |this, _: &ClickEvent, _, cx| {
                                this.recycle_list(cx);
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        button(
                            "delete-permanently",
                            t("Delete permanently"),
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
                    .text_size(scaled(12.))
                    .line_height(scaled(16.))
                    .text_color(c(TEXT_3))
                    .child(t(
                        "Moving to the Recycle Bin frees the space only after you empty the bin.",
                    )),
            )
    }

    /// Asks before deleting for good, and before anything that carries a
    /// warning goes to the Recycle Bin. It names the amount and the warnings.
    pub fn render_confirm(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(confirm) = &self.confirm else {
            return div().into_any_element();
        };
        let count = confirm.paths.len();
        let bin = &self.special.bin;
        let (title, explanation, proceed, kind) = if confirm.permanently {
            (
                tn!(
                    count as u64,
                    "Delete {} item permanently?",
                    "Delete {} items permanently?"
                ),
                match &confirm.no_bin {
                    Some(place) => {
                        tf!(
                            "{} has no Recycle Bin. These files cannot be restored.",
                            place
                        )
                    }
                    None if bin.holds(&confirm.paths) => {
                        t("These files leave the Recycle Bin and cannot be restored.").to_string()
                    }
                    None => {
                        t("These files skip the Recycle Bin and cannot be restored.").to_string()
                    }
                },
                if confirm.total > 0 {
                    tf!("Delete {} permanently", format_size(confirm.total))
                } else {
                    t("Delete permanently").to_string()
                },
                ButtonKind::DangerFill,
            )
        } else {
            (
                tn!(
                    count as u64,
                    "Move {} item to the Recycle Bin?",
                    "Move {} items to the Recycle Bin?"
                ),
                if count == 1 {
                    t("It carries a warning. You can restore it from the Recycle Bin.").to_string()
                } else {
                    t("Some of them carry a warning. You can restore them from the Recycle Bin.")
                        .to_string()
                },
                t("Move to Recycle Bin").to_string(),
                ButtonKind::Primary,
            )
        };
        let paths = confirm.paths.iter().take(5).map(|path| {
            // What is in the Recycle Bin goes by where it was deleted from.
            let shown = bin.item(path).map(|item| item.original());
            clipped(shown.as_ref().unwrap_or(path).display().to_string())
                .font_family(MONO_FONT)
                .text_size(scaled(12.))
                .line_height(scaled(18.))
                .text_color(c(TEXT_2))
        });
        let warnings = confirm
            .cautions
            .iter()
            .take(WARNINGS_SHOWN)
            .map(|(path, caution)| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon("icons/triangle-alert.svg", 14., TEXT))
                    .child(clipped(name_of(path)).flex_none().max_w(scaled(200.)))
                    .child(clipped(caution.note()).flex_1().text_color(c(TEXT_2)))
            });
        let more_warnings = confirm.cautions.len().saturating_sub(WARNINGS_SHOWN);

        div()
            .id("scrim")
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
                    this.confirm = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("confirm")
                    .occlude()
                    .w(scaled(520.))
                    .p(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .rounded(px(6.))
                    .bg(c(DECK))
                    .border_1()
                    .border_color(c(if confirm.permanently { DANGER } else { LINE_2 }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .text_size(scaled(17.))
                            .line_height(scaled(22.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(div().text_color(c(TEXT_2)).child(explanation))
                    .child(
                        div()
                            .p(px(10.))
                            .flex()
                            .flex_col()
                            .rounded(px(4.))
                            .bg(c(CHROME))
                            .children(paths)
                            .when(count > 5, |list| {
                                list.child(
                                    div()
                                        .text_size(scaled(12.))
                                        .text_color(c(TEXT_3))
                                        .child(tf!("and {} more", count - 5)),
                                )
                            }),
                    )
                    .when(!confirm.cautions.is_empty(), |dialog| {
                        dialog.child(div().flex().flex_col().gap(px(4.)).children(warnings).when(
                            more_warnings > 0,
                            |list| {
                                list.child(
                                    div()
                                        .pl(px(22.))
                                        .text_size(scaled(12.))
                                        .text_color(c(TEXT_3))
                                        .child(tf!("and {} more with a warning", more_warnings)),
                                )
                            },
                        ))
                    })
                    .when(confirm.checked != Checked::Done, |dialog| {
                        dialog.child(
                            div()
                                .text_size(scaled(12.))
                                .line_height(scaled(16.))
                                .text_color(c(TEXT_3))
                                .child(t("Looking for files in use\u{2026}")),
                        )
                    })
                    .child(
                        div()
                            .pt(px(4.))
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(
                                button(
                                    "confirm-cancel",
                                    t("Cancel"),
                                    ButtonKind::Plain,
                                    !confirm.on_delete_button,
                                )
                                .on_click(cx.listener(
                                    |this, _: &ClickEvent, _, cx| {
                                        this.confirm = None;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                button("confirm-delete", proceed, kind, confirm.on_delete_button)
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.confirm_delete(cx);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}

/// A sentence with a key drawn where it has `{}`.
fn with_key(sentence: &'static str, key: Option<String>) -> gpui::Div {
    let (before, after) = sentence.split_once("{}").unwrap_or((sentence, ""));
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_color(c(TEXT_2))
        .child(before.trim_end())
        .children(key.map(keycap))
        .child(after.trim_start())
}
