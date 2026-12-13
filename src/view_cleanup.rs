//! The pages of the deletion list mode beyond the list itself: what a scan
//! suggests clearing, the files with the same content, what Windows is
//! holding, and the log of what was deleted.

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Stateful, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px, uniform_list,
};

use crate::{
    app::{Estiba, Mode},
    cleanup::{DupeRow, LogRow, Page, Row, Search, name_of},
    duplicates,
    files::{self, format_clock, format_count, format_date, format_size, format_time},
    held::Size,
    lang::{t, tc, tf, tn},
    theme::*,
    ui::{ButtonKind, button, clipped, icon, keycap, list_item},
};

const SUGGESTION_ROW_H: f32 = 36.;

impl Estiba {
    /// The row that switches between the pages, with what each one holds.
    pub fn render_pages(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (suggested, suggested_size) = self.suggested_total();
        let held = self.held_total();
        let (_, extra) = self.dupes_total();
        let segments = Page::ALL.into_iter().enumerate().map(|(index, page)| {
            let on = self.cleanup.page == page;
            let count = match page {
                Page::Marked if !self.marks.is_empty() => Some(self.marks.len().to_string()),
                Page::Suggestions if suggested > 0 => Some(format_size(suggested_size)),
                Page::Duplicates if extra > 0 => Some(format_size(extra)),
                Page::Windows if held > 0 => Some(format_size(held)),
                _ => None,
            };
            div()
                .id(("page", index))
                .h(scaled(26.))
                .px(px(10.))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .rounded(px(3.))
                .cursor_pointer()
                .text_color(c(if on { TEXT } else { TEXT_2 }))
                .when(on, |segment| segment.bg(c(RAISED)))
                .when(!on, |segment| segment.hover(|style| style.bg(c(HOVER))))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.set_page(page, cx);
                    cx.notify();
                }))
                .child(page.label())
                .when_some(count, |segment, count| {
                    segment.child(div().text_color(c(TEXT_2)).child(count))
                })
        });

        let context = match (self.cleanup.page, &self.scan) {
            (Page::Suggestions, Some(scan)) if self.cleanup.finding => {
                tf!(
                    "Looking through the scan of {}\u{2026}",
                    scan.root.display()
                )
            }
            (Page::Suggestions, Some(scan)) => tf!(
                "From the scan of {} at {}",
                scan.root.display(),
                format_clock(scan.finished)
            ),
            (Page::Duplicates, Some(scan)) if !self.cleanup.dupes.rows.is_empty() => {
                let dupes = &self.cleanup.dupes;
                match dupes.search {
                    Search::Running => self.dupes_progress(),
                    Search::Stopped => match dupes.candidates {
                        Some((all, _)) => tf!(
                            "Stopped after {} of {}",
                            format_count(dupes.compared),
                            files::plural(all, "file", "files")
                        ),
                        None => t("Stopped").to_string(),
                    },
                    _ => tn!(
                        dupes.compared,
                        "{} file compared, from the scan of {} at {}",
                        "{} files compared, from the scan of {} at {}",
                        files::place_name(&scan.root),
                        format_clock(scan.finished)
                    ),
                }
            }
            (Page::Windows, _) => {
                t("Estiba does not delete these. Each one says how Windows gives the space back.")
                    .to_string()
            }
            (Page::Log, _) => t("What Estiba deleted on this computer, newest first.").to_string(),
            _ => String::new(),
        };

        div()
            .h(scaled(40.))
            .px(px(12.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .border_b_1()
            .border_color(c(LINE))
            .child(
                div()
                    .p(px(2.))
                    .flex()
                    .flex_none()
                    .gap(px(2.))
                    .rounded(px(4.))
                    .bg(c(DECK))
                    .border_1()
                    .border_color(c(LINE))
                    .children(segments),
            )
            .child(
                clipped(context)
                    .flex_1()
                    .text_size(scaled(12.))
                    .line_height(scaled(16.))
                    .text_color(c(TEXT_2)),
            )
            .when(
                self.cleanup.page == Page::Duplicates && !self.cleanup.dupes.rows.is_empty(),
                |row| row.child(self.render_dupes_button(cx)),
            )
    }

    pub fn render_suggestions(&self, cx: &mut Context<Self>) -> impl IntoElement {
        if self.cleanup.rows.is_empty() {
            return self.render_no_suggestions(cx);
        }
        let list = uniform_list(
            "suggestions",
            self.cleanup.rows.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|index| match this.cleanup.rows[index] {
                        Row::Group(group) => this.render_group_row(index, group, cx),
                        Row::Item(group, item) => this.render_item_row(index, group, item, cx),
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.cleanup.scroll)
        .flex_1()
        .min_h_0();

        div()
            .size_full()
            .py(px(4.))
            .flex()
            .flex_col()
            .child(list)
            .into_any_element()
    }

    fn render_group_row(&self, index: usize, group: usize, cx: &mut Context<Self>) -> AnyElement {
        let info = &self.cleanup.groups[group];
        let on_bone = index == self.cleanup.cursor;
        let open = self.group_is_open(info);
        let marked = self.marked_in(info);
        let all_marked = marked == info.items.len();
        let secondary = if on_bone { ON_BONE_2 } else { TEXT_2 };

        list_item(
            div()
                .id(("suggestion-group", index))
                .h(scaled(SUGGESTION_ROW_H))
                .mx(px(4.))
                .pl(px(8.))
                .pr(px(10.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(3.))
                .cursor_pointer()
                .when(on_bone, |row| row.bg(c(BONE)).text_color(c(ON_BONE)))
                .when(!on_bone, |row| row.hover(|style| style.bg(c(HOVER))))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.toggle_group_open(group);
                    cx.notify();
                }))
                .child(icon(
                    if open {
                        "icons/chevron-down.svg"
                    } else {
                        "icons/chevron-right.svg"
                    },
                    12.,
                    secondary,
                ))
                .child(
                    div()
                        .flex_none()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(info.kind.title()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(scaled(12.))
                        .text_color(c(secondary))
                        .child(files::plural(info.items.len() as u64, "item", "items")),
                )
                .child(
                    clipped(info.kind.about())
                        .flex_1()
                        .text_size(scaled(12.))
                        .text_color(c(if on_bone { ON_BONE_2 } else { TEXT_3 })),
                )
                .when(marked > 0, |row| {
                    row.child(
                        div()
                            .flex_none()
                            .text_size(scaled(12.))
                            .text_color(c(if on_bone { DANGER_ON_BONE } else { DANGER }))
                            .child(tf!("{} on the list", marked)),
                    )
                })
                .child(
                    div()
                        .w(scaled(72.))
                        .flex()
                        .flex_none()
                        .justify_end()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format_size(info.size)),
                )
                .child(
                    div()
                        .id(("suggestion-group-add", index))
                        .w(scaled(84.))
                        .h(scaled(22.))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .rounded(px(3.))
                        .border_1()
                        .border_color(c(LINE_2))
                        .bg(c(RAISED))
                        .text_size(scaled(12.))
                        .text_color(c(TEXT))
                        .cursor_pointer()
                        .hover(|style| style.bg(c(RAISED_HOVER)))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.cleanup.cursor = index;
                            this.toggle_group_marks(group, cx);
                            cx.notify();
                        }))
                        .child(if all_marked {
                            t("Remove all")
                        } else {
                            t("Add all")
                        }),
                ),
        )
        .into_any_element()
    }

    fn render_item_row(
        &self,
        index: usize,
        group: usize,
        item: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let item = &self.cleanup.groups[group].items[item];
        let on_bone = index == self.cleanup.cursor;
        let marked = self.is_marked(&item.path);
        let category = Category::from_name(&item.name);
        let text = if on_bone { ON_BONE } else { TEXT };
        let secondary = if on_bone { ON_BONE_2 } else { TEXT_2 };
        let tertiary = if on_bone { ON_BONE_2 } else { TEXT_3 };
        let danger = if on_bone { DANGER_ON_BONE } else { DANGER };
        let button_hover = if on_bone { METER_TRACK_ON_BONE } else { RAISED };
        let location = item
            .path
            .parent()
            .map(|parent| parent.display().to_string())
            .unwrap_or_default();
        let row_button = |id: &'static str, glyph: &'static str| {
            div()
                .id((id, index))
                .size(scaled(22.))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .rounded(px(3.))
                .cursor_pointer()
                .hover(move |style| style.bg(c(button_hover)))
                .child(icon(glyph, 14., secondary))
        };

        list_item(
            div()
                .id(("suggestion", index))
                .h(scaled(SUGGESTION_ROW_H))
                .mx(px(4.))
                .pl(px(26.))
                .pr(px(10.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(3.))
                .cursor_pointer()
                .text_color(c(text))
                .when(on_bone, |row| row.bg(c(BONE)))
                .when(!on_bone, |row| row.hover(|style| style.bg(c(HOVER))))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.cleanup.cursor = index;
                    cx.notify();
                }))
                .child(div().w(scaled(12.)).flex_none().when(marked, |gutter| {
                    gutter.child(icon("icons/trash-2.svg", 12., danger))
                }))
                .child(if item.is_dir {
                    icon("icons/folder.svg", 16., secondary)
                } else {
                    icon(
                        category.icon(),
                        16.,
                        if on_bone { ON_BONE } else { category.color() },
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(clipped(item.name.to_string()).line_height(scaled(17.)))
                        .child(
                            div()
                                .flex()
                                .gap(px(10.))
                                .text_size(scaled(12.))
                                .line_height(scaled(15.))
                                .child(
                                    clipped(item.why.clone())
                                        .flex_none()
                                        .max_w(scaled(420.))
                                        .text_color(c(secondary)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis_start()
                                        .text_color(c(tertiary))
                                        .child(location),
                                ),
                        ),
                )
                .child(
                    div()
                        .w(scaled(72.))
                        .flex()
                        .flex_none()
                        .justify_end()
                        .text_color(c(if marked { danger } else { secondary }))
                        .child(format_size(item.size)),
                )
                .child(
                    row_button("suggestion-show", "icons/folder-open.svg").on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.show_suggestion_in_browse(index);
                            cx.notify();
                        },
                    )),
                )
                .child(
                    row_button(
                        "suggestion-add",
                        if marked {
                            "icons/x.svg"
                        } else {
                            "icons/plus.svg"
                        },
                    )
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.cleanup.cursor = index;
                            this.toggle_suggestion(index, cx);
                            cx.notify();
                        },
                    )),
                ),
        )
        .into_any_element()
    }

    fn render_no_suggestions(&self, cx: &mut Context<Self>) -> AnyElement {
        let (title, detail): (&str, String) = match &self.scan {
            _ if self.scanning.is_some() => (
                t("Scanning"),
                t("Suggestions show here when the scan ends.").to_string(),
            ),
            None => (
                t("Suggestions come from a scan"),
                t("Scan a drive or a folder, and what is usually safe to clear is listed here: temp files, caches, old downloads, empty folders, installers of what is installed, and what developer tools leave behind.").to_string(),
            ),
            Some(_) if self.cleanup.finding => (
                t("Looking through the scan"),
                t("This takes a moment on a large drive.").to_string(),
            ),
            Some(scan) => (
                t("Nothing to suggest"),
                tf!("The scan of {} holds no temp files, caches, old downloads, empty folders, installers of what is installed or developer leftovers.", files::place_name(&scan.root)),
            ),
        };
        let needs_scan = self.scan.is_none() && self.scanning.is_none();

        div()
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
                    .child(title),
            )
            .child(
                div()
                    .max_w(scaled(520.))
                    .px(px(20.))
                    .text_color(c(TEXT_2))
                    .text_center()
                    .child(detail),
            )
            .when(needs_scan, |block| {
                block.child(
                    div()
                        .pt(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            button(
                                "suggestions-scan",
                                t("Go to disk usage"),
                                ButtonKind::Primary,
                                false,
                            )
                            .on_click(cx.listener(
                                |this, _: &ClickEvent, _, cx| {
                                    this.set_mode(Mode::Disk);
                                    cx.notify();
                                },
                            )),
                        )
                        .children(self.key_now("Enter").map(keycap)),
                )
            })
            .into_any_element()
    }

    pub fn render_held(&self, cx: &mut Context<Self>) -> AnyElement {
        let list = &self.cleanup.held;
        if list.items.is_empty() {
            let (title, detail) = if list.looking {
                (t("Looking at what Windows holds"), "")
            } else {
                (
                    t("Windows holds nothing to show here"),
                    t(
                        "No hibernation file, page file, update downloads or earlier Windows on the drives.",
                    ),
                )
            };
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
                        .child(title),
                )
                .child(
                    div()
                        .max_w(scaled(520.))
                        .px(px(20.))
                        .text_color(c(TEXT_2))
                        .text_center()
                        .child(detail),
                )
                .into_any_element();
        }

        let rows = list.items.iter().enumerate().map(|(index, item)| {
            let cursor = index == list.cursor;
            let action = item.kind.action();
            let path = match item.with {
                Some(other) => tf!("{} and {}", item.path.display(), other),
                None => item.path.display().to_string(),
            };
            let (size, size_color) = match item.size {
                Size::Known(size) => (format_size(size), TEXT),
                Size::Partly(size) => (tf!("at least {}", format_size(size)), TEXT),
                Size::Measuring => (t("Measuring\u{2026}").to_string(), TEXT_3),
                Size::Hidden => (t("Size not shown").to_string(), TEXT_3),
            };
            let reserve = match item.size {
                Size::Partly(_) => Some(t(
                    "Windows kept part of it from being read, so it holds more than this.",
                )),
                Size::Hidden => Some(t("Windows shows its size only to an administrator.")),
                Size::Known(_) | Size::Measuring => None,
            };

            div()
                .id(("held", index))
                .mx(px(4.))
                .px(px(12.))
                .py(px(10.))
                .flex()
                .items_start()
                .gap(px(12.))
                .rounded(px(3.))
                .when(cursor, |row| row.bg(c(TRAIL)))
                .cursor_pointer()
                .when(!cursor, |row| row.hover(|style| style.bg(c(HOVER))))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.cleanup.held.cursor = index;
                    cx.notify();
                }))
                .child(div().pt(px(2.)).flex_none().child(icon(
                    if item.is_dir {
                        "icons/folder.svg"
                    } else {
                        "icons/file-cog.svg"
                    },
                    16.,
                    TEXT_2,
                )))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap(px(10.))
                                .child(
                                    div()
                                        .flex_none()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(item.kind.title()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis_start()
                                        .font_family(MONO_FONT)
                                        .text_size(scaled(12.))
                                        .text_color(c(TEXT_3))
                                        .child(path),
                                ),
                        )
                        .child(
                            div()
                                .text_size(scaled(12.))
                                .line_height(scaled(17.))
                                .text_color(c(TEXT_2))
                                .child(item.kind.about()),
                        )
                        .child(
                            div()
                                .text_size(scaled(12.))
                                .line_height(scaled(17.))
                                .text_color(c(TEXT_2))
                                .child(item.kind.how()),
                        )
                        .when_some(reserve, |column, reserve| {
                            column.child(
                                div()
                                    .text_size(scaled(12.))
                                    .line_height(scaled(17.))
                                    .text_color(c(TEXT_3))
                                    .child(reserve),
                            )
                        }),
                )
                .child(
                    div()
                        .w(scaled(190.))
                        .flex()
                        .flex_none()
                        .flex_col()
                        .items_end()
                        .gap(px(8.))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(size_color))
                                .child(size),
                        )
                        .child(
                            div()
                                .id(("held-action", index))
                                .h(scaled(26.))
                                .px(px(10.))
                                .flex()
                                .flex_none()
                                .items_center()
                                .rounded(px(4.))
                                .border_1()
                                .border_color(c(LINE_2))
                                .bg(c(RAISED))
                                .cursor_pointer()
                                .text_size(scaled(12.))
                                .hover(|style| style.bg(c(RAISED_HOVER)))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.run_held_action(index, cx);
                                    cx.notify();
                                }))
                                .child(action.label()),
                        ),
                )
        });

        div()
            .id("held-list")
            .size_full()
            .py(px(4.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .overflow_y_scroll()
            .children(rows)
            .into_any_element()
    }

    pub fn render_log(&self, cx: &mut Context<Self>) -> AnyElement {
        let log = &self.cleanup.log;
        if log.rows.is_empty() {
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
                        .child(t("Nothing deleted yet")),
                )
                .child(
                    div()
                        .max_w(scaled(520.))
                        .px(px(20.))
                        .text_color(c(TEXT_2))
                        .text_center()
                        .child(
                            t("What you delete with Estiba is written down here, with how much it took."),
                        ),
                )
                .into_any_element();
        }

        let list = uniform_list(
            "deleted-log",
            log.rows.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|index| match this.cleanup.log.rows[index] {
                        LogRow::Entry(entry) => this.render_log_entry(index, entry, cx),
                        LogRow::Item(entry, item) => this.render_log_item(index, entry, item, cx),
                        LogRow::More(entry) => this.render_log_more(index, entry, cx),
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&log.scroll)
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
                    .py(px(4.))
                    .flex()
                    .flex_col()
                    .child(list),
            )
            .child(self.render_log_summary())
            .into_any_element()
    }

    fn render_log_entry(&self, index: usize, entry: usize, cx: &mut Context<Self>) -> AnyElement {
        let info = &self.cleanup.log.entries[entry];
        let on_bone = index == self.cleanup.log.cursor;
        let open = self.log_entry_is_open(info);
        let secondary = if on_bone { ON_BONE_2 } else { TEXT_2 };
        let what = match info.items.first() {
            Some(first) if info.count() == 1 => name_of(&first.path),
            Some(first) => tf!(
                "{} and {} more",
                name_of(&first.path),
                format_count(info.count() - 1)
            ),
            None => files::plural(info.count(), "item", "items"),
        };

        list_item(
            div()
                .id(("log-entry", index))
                .h(scaled(SUGGESTION_ROW_H))
                .mx(px(4.))
                .pl(px(8.))
                .pr(px(12.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(3.))
                .cursor_pointer()
                .when(on_bone, |row| row.bg(c(BONE)).text_color(c(ON_BONE)))
                .when(!on_bone, |row| row.hover(|style| style.bg(c(HOVER))))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.toggle_log_entry(entry);
                    cx.notify();
                }))
                .child(icon(
                    if open {
                        "icons/chevron-down.svg"
                    } else {
                        "icons/chevron-right.svg"
                    },
                    12.,
                    secondary,
                ))
                .child(
                    div()
                        .flex_none()
                        .font_family(MONO_FONT)
                        .text_size(scaled(12.))
                        .text_color(c(secondary))
                        .child(format_time(Some(info.when()))),
                )
                .child(clipped(what).flex_1().font_weight(FontWeight::SEMIBOLD))
                .child(
                    div()
                        .flex_none()
                        .text_size(scaled(12.))
                        .text_color(c(match (info.permanently, on_bone) {
                            (true, true) => DANGER_ON_BONE,
                            (true, false) => DANGER,
                            (false, _) => secondary,
                        }))
                        .child(if info.permanently {
                            t("Deleted for good")
                        } else {
                            t("To the Recycle Bin")
                        }),
                )
                .child(
                    div()
                        .w(scaled(72.))
                        .flex()
                        .flex_none()
                        .justify_end()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format_size(info.freed)),
                ),
        )
        .into_any_element()
    }

    fn render_log_item(
        &self,
        index: usize,
        entry: usize,
        item: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let item = &self.cleanup.log.entries[entry].items[item];
        let on_bone = index == self.cleanup.log.cursor;
        let name = name_of(&item.path);
        let category = Category::from_name(&name);
        let secondary = if on_bone { ON_BONE_2 } else { TEXT_2 };
        let location = item
            .path
            .parent()
            .map(|parent| parent.display().to_string())
            .unwrap_or_default();

        list_item(
            div()
                .id(("log-item", index))
                .h(scaled(SUGGESTION_ROW_H))
                .mx(px(4.))
                .pl(px(28.))
                .pr(px(12.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(3.))
                .cursor_pointer()
                .when(on_bone, |row| row.bg(c(BONE)).text_color(c(ON_BONE)))
                .when(!on_bone, |row| row.hover(|style| style.bg(c(HOVER))))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.cleanup.log.cursor = index;
                    cx.notify();
                }))
                .child(if item.is_dir {
                    icon("icons/folder.svg", 16., secondary)
                } else {
                    icon(
                        category.icon(),
                        16.,
                        if on_bone { ON_BONE } else { category.color() },
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(clipped(name).line_height(scaled(17.)))
                        .child(
                            div()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis_start()
                                .text_size(scaled(12.))
                                .line_height(scaled(15.))
                                .text_color(c(if on_bone { ON_BONE_2 } else { TEXT_3 }))
                                .child(location),
                        ),
                )
                .child(
                    div()
                        .w(scaled(72.))
                        .flex()
                        .flex_none()
                        .justify_end()
                        .text_color(c(secondary))
                        .child(format_size(item.size)),
                )
                .child(
                    div()
                        .id(("log-item-show", index))
                        .size(scaled(22.))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .rounded(px(3.))
                        .cursor_pointer()
                        .hover(move |style| {
                            style.bg(c(if on_bone { METER_TRACK_ON_BONE } else { RAISED }))
                        })
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.cleanup.log.cursor = index;
                            this.show_log_item_place(index);
                            cx.notify();
                        }))
                        .child(icon("icons/folder-open.svg", 14., secondary)),
                ),
        )
        .into_any_element()
    }

    fn render_log_more(&self, index: usize, entry: usize, cx: &mut Context<Self>) -> AnyElement {
        let more = self.cleanup.log.entries[entry].more;
        let on_bone = index == self.cleanup.log.cursor;
        list_item(
            div()
                .id(("log-more", index))
                .h(scaled(SUGGESTION_ROW_H))
                .mx(px(4.))
                .pl(px(52.))
                .pr(px(12.))
                .flex()
                .items_center()
                .rounded(px(3.))
                .text_size(scaled(12.))
                .text_color(c(if on_bone { ON_BONE_2 } else { TEXT_3 }))
                .when(on_bone, |row| row.bg(c(BONE)))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.cleanup.log.cursor = index;
                    cx.notify();
                }))
                .child(tn!(
                    more,
                    "and {} smaller item, not listed by name",
                    "and {} smaller items, not listed by name"
                )),
        )
        .into_any_element()
    }

    fn render_log_summary(&self) -> impl IntoElement {
        let totals = self.log_totals();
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
                            .child(format_size(totals.for_good + totals.to_bin)),
                    )
                    .child(div().text_color(c(TEXT_2)).child(tn!(
                        totals.deletions as u64,
                        "deleted in {} deletion since {}",
                        "deleted in {} deletions since {}",
                        format_date(totals.first)
                    ))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(fact(t("Deleted for good"), format_size(totals.for_good)))
                    .child(fact(t("Moved to the Recycle Bin"), format_size(totals.to_bin))),
            )
            .child(
                div()
                    .text_size(scaled(12.))
                    .line_height(scaled(17.))
                    .text_color(c(TEXT_3))
                    .child(
                        t("What went to the Recycle Bin frees its space when the bin is emptied. The log keeps the newest 500 deletions."),
                    ),
            )
    }
}

const SAME_SIZE_FLOOR: &str = "64 KB";

fn small_button(id: &'static str, label: &'static str) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .h(scaled(24.))
        .px(px(10.))
        .flex()
        .flex_none()
        .items_center()
        .rounded(px(3.))
        .border_1()
        .border_color(c(LINE_2))
        .bg(c(RAISED))
        .text_size(scaled(12.))
        .cursor_pointer()
        .hover(|style| style.bg(c(RAISED_HOVER)))
        .child(label)
}

impl Estiba {
    /// How far a running search is: files dealt with, and what was read.
    fn dupes_progress(&self) -> String {
        let dupes = &self.cleanup.dupes;
        let Some(progress) = &dupes.progress else {
            return String::new();
        };
        let done = progress.files.load(std::sync::atomic::Ordering::Relaxed);
        let read = progress.bytes.load(std::sync::atomic::Ordering::Relaxed);
        match dupes.candidates {
            Some((all, _)) => tf!(
                "{} of {} compared, {} read",
                format_count(done),
                files::plural(all, "file", "files"),
                format_size(read)
            ),
            None => tf!("{} read", format_size(read)),
        }
    }

    /// Stops a running search, or starts one again.
    fn render_dupes_button(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.cleanup.dupes.search == Search::Running {
            small_button("dupes-stop", t("Stop"))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.stop_dupes();
                    cx.notify();
                }))
                .into_any_element()
        } else {
            small_button("dupes-again", t("Look again"))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.start_dupes(cx);
                    cx.notify();
                }))
                .into_any_element()
        }
    }

    pub fn render_dupes(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.cleanup.dupes.rows.is_empty() {
            return self.render_no_dupes(cx);
        }
        let list = uniform_list(
            "duplicates",
            self.cleanup.dupes.rows.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|index| match this.cleanup.dupes.rows[index] {
                        DupeRow::Group(group) => this.render_dupe_group(index, group, cx),
                        DupeRow::Copy(group, copy) => this.render_dupe_copy(index, group, copy, cx),
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.cleanup.dupes.scroll)
        .flex_1()
        .min_h_0();

        div()
            .size_full()
            .py(px(4.))
            .flex()
            .flex_col()
            .child(list)
            .into_any_element()
    }

    fn render_dupe_group(&self, index: usize, group: usize, cx: &mut Context<Self>) -> AnyElement {
        let info: &duplicates::Group = &self.cleanup.dupes.groups[group];
        let on_bone = index == self.cleanup.dupes.cursor;
        let open = self.dupe_group_is_open(info);
        let marked = self.marked_in_dupes(info);
        let staying = info.copies.len() - marked;
        let name = name_of(&info.copies[0].path);
        let category = Category::from_name(&name);
        let secondary = if on_bone { ON_BONE_2 } else { TEXT_2 };
        let danger = if on_bone { DANGER_ON_BONE } else { DANGER };

        list_item(
            div()
                .id(("dupe-group", index))
                .h(scaled(SUGGESTION_ROW_H))
                .mx(px(4.))
                .pl(px(8.))
                .pr(px(10.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(3.))
                .cursor_pointer()
                .when(on_bone, |row| row.bg(c(BONE)).text_color(c(ON_BONE)))
                .when(!on_bone, |row| row.hover(|style| style.bg(c(HOVER))))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.toggle_dupe_group_open(group);
                    cx.notify();
                }))
                .child(icon(
                    if open {
                        "icons/chevron-down.svg"
                    } else {
                        "icons/chevron-right.svg"
                    },
                    12.,
                    secondary,
                ))
                .child(icon(
                    category.icon(),
                    16.,
                    if on_bone { ON_BONE } else { category.color() },
                ))
                .child(
                    clipped(name)
                        .flex_initial()
                        .min_w_0()
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(scaled(12.))
                        .text_color(c(secondary))
                        .child(tf!(
                            "{} copies, {} each",
                            info.copies.len(),
                            format_size(info.size)
                        )),
                )
                .child(div().flex_1())
                .when(marked > 0, |row| {
                    row.child(
                        div()
                            .flex_none()
                            .text_size(scaled(12.))
                            .text_color(c(danger))
                            .child(if staying == 0 {
                                t("No copy stays").to_string()
                            } else {
                                tf!("{} on the list", marked)
                            }),
                    )
                })
                .child(
                    div()
                        .w(scaled(104.))
                        .flex()
                        .flex_none()
                        .justify_end()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tf!("{} extra", format_size(info.extra()))),
                )
                .child(
                    div()
                        .id(("dupe-group-add", index))
                        .w(scaled(84.))
                        .h(scaled(22.))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .rounded(px(3.))
                        .border_1()
                        .border_color(c(LINE_2))
                        .bg(c(RAISED))
                        .text_size(scaled(12.))
                        .text_color(c(TEXT))
                        .cursor_pointer()
                        .hover(|style| style.bg(c(RAISED_HOVER)))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.cleanup.dupes.cursor = index;
                            this.toggle_dupe_group_marks(group, cx);
                            cx.notify();
                        }))
                        .child(if staying > 1 {
                            tc!("All but one", "a button")
                        } else {
                            t("Off the list")
                        }),
                ),
        )
        .into_any_element()
    }

    fn render_dupe_copy(
        &self,
        index: usize,
        group: usize,
        copy: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let copy = &self.cleanup.dupes.groups[group].copies[copy];
        let on_bone = index == self.cleanup.dupes.cursor;
        let marked = self.is_on_the_list(&copy.path);
        let text = if on_bone { ON_BONE } else { TEXT };
        let secondary = if on_bone { ON_BONE_2 } else { TEXT_2 };
        let tertiary = if on_bone { ON_BONE_2 } else { TEXT_3 };
        let danger = if on_bone { DANGER_ON_BONE } else { DANGER };
        let button_hover = if on_bone { METER_TRACK_ON_BONE } else { RAISED };
        let location = copy
            .path
            .parent()
            .map(|parent| parent.display().to_string())
            .unwrap_or_default();
        let row_button = |id: &'static str, glyph: &'static str| {
            div()
                .id((id, index))
                .size(scaled(22.))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .rounded(px(3.))
                .cursor_pointer()
                .hover(move |style| style.bg(c(button_hover)))
                .child(icon(glyph, 14., secondary))
        };

        list_item(
            div()
                .id(("dupe", index))
                .h(scaled(SUGGESTION_ROW_H))
                .mx(px(4.))
                .pl(px(26.))
                .pr(px(10.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(3.))
                .cursor_pointer()
                .text_color(c(text))
                .when(on_bone, |row| row.bg(c(BONE)))
                .when(!on_bone, |row| row.hover(|style| style.bg(c(HOVER))))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.cleanup.dupes.cursor = index;
                    cx.notify();
                }))
                .child(div().w(scaled(12.)).flex_none().when(marked, |gutter| {
                    gutter.child(icon("icons/trash-2.svg", 12., danger))
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(clipped(name_of(&copy.path)).line_height(scaled(17.)))
                        .child(
                            div()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis_start()
                                .text_size(scaled(12.))
                                .line_height(scaled(15.))
                                .text_color(c(tertiary))
                                .child(location),
                        ),
                )
                .child(
                    div()
                        .w(scaled(128.))
                        .flex()
                        .flex_none()
                        .justify_end()
                        .text_size(scaled(12.))
                        .text_color(c(if marked { danger } else { secondary }))
                        .child(format_time(copy.modified)),
                )
                .child(
                    row_button("dupe-show", "icons/folder-open.svg").on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.show_dupe_in_browse(index);
                            cx.notify();
                        },
                    )),
                )
                .child(
                    row_button(
                        "dupe-add",
                        if marked {
                            "icons/x.svg"
                        } else {
                            "icons/plus.svg"
                        },
                    )
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.cleanup.dupes.cursor = index;
                            this.toggle_dupe(index, cx);
                            cx.notify();
                        },
                    )),
                ),
        )
        .into_any_element()
    }

    fn render_no_dupes(&self, cx: &mut Context<Self>) -> AnyElement {
        enum Next {
            Nothing,
            Scan,
            Look,
            Stop,
            Again,
        }
        let dupes = &self.cleanup.dupes;
        let scan = self.scan.as_ref().filter(|_| !self.scan_is_live());
        let (title, detail, next): (&str, String, Next) = match (scan, dupes.search) {
            (None, _) if self.scanning.is_some() => (
                t("Scanning"),
                t("Duplicates can be looked for when the scan ends.").to_string(),
                Next::Nothing,
            ),
            (None, _) => (
                t("Duplicates are found in a scan"),
                t("Scan a drive or a folder. Estiba then reads the files that have the size of another one, and lists the ones with the same content.").to_string(),
                Next::Scan,
            ),
            (Some(_), Search::Running) => (
                t("Reading files"),
                tf!("{}. Groups show here as they are found.", self.dupes_progress()),
                Next::Stop,
            ),
            (Some(_), Search::Done) => (
                t("No duplicates"),
                tf!("None of the {} that have the size of another one has the same content.", files::plural(dupes.compared, "file", "files")),
                Next::Again,
            ),
            (Some(_), Search::Stopped) => (
                t("Stopped"),
                tf!("Nothing was found in the {} dealt with so far.", files::plural(dupes.compared, "file", "files")),
                Next::Again,
            ),
            (Some(scan), Search::NotRun) => match dupes.candidates {
                Some((0, _)) => (
                    t("No two files have the same size"),
                    tf!("The scan of {} holds no two files of {} or more with the same size, so none is a copy of another.", files::place_name(&scan.root), SAME_SIZE_FLOOR),
                    Next::Nothing,
                ),
                Some((count, bytes)) => (
                    t("Look for files with the same content"),
                    tf!("{} of {} or more have the size of another one, {} in all. Estiba reads them to tell which are the same. Nothing is marked until you say so.", files::plural(count, "file", "files"), SAME_SIZE_FLOOR, format_size(bytes)),
                    Next::Look,
                ),
                None => ("", String::new(), Next::Nothing),
            },
        };

        let action = match next {
            Next::Nothing => None,
            Next::Scan => Some((
                button(
                    "dupes-scan",
                    t("Go to disk usage"),
                    ButtonKind::Primary,
                    false,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.set_mode(Mode::Disk);
                    cx.notify();
                })),
                "Enter",
            )),
            Next::Look => Some((
                button(
                    "dupes-look",
                    t("Look for duplicates"),
                    ButtonKind::Primary,
                    false,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.start_dupes(cx);
                    cx.notify();
                })),
                "Enter",
            )),
            Next::Stop => Some((
                button("dupes-stop-big", t("Stop"), ButtonKind::Plain, false).on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.stop_dupes();
                        cx.notify();
                    }),
                ),
                "Esc",
            )),
            Next::Again => Some((
                button("dupes-again-big", t("Look again"), ButtonKind::Plain, false).on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.start_dupes(cx);
                        cx.notify();
                    }),
                ),
                "F5",
            )),
        };

        div()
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
                    .child(title),
            )
            .child(
                div()
                    .max_w(scaled(520.))
                    .px(px(20.))
                    .text_color(c(TEXT_2))
                    .text_center()
                    .child(detail),
            )
            .when_some(action, |block, (button, key)| {
                block.child(
                    div()
                        .pt(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(button)
                        .children(self.key_now(key).map(keycap)),
                )
            })
            .into_any_element()
    }
}
