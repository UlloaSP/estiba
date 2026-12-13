//! The list of what was found in a scan by name, drawn over the window.

use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, MouseButton, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, uniform_list,
};

use crate::{
    app::Estiba,
    files::{format_count, format_size},
    find::{self, SHOWN_MAX},
    lang::{t, tf},
    places,
    theme::*,
    ui::{ButtonKind, button, clipped, editing, icon, list_item, rows_shown},
};

const WIDTH: f32 = 640.;
const ROWS_SHOWN: usize = 14;
const NAME_W: f32 = 280.;
const SIZE_W: f32 = 64.;

impl Estiba {
    pub fn render_find(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(list) = &self.find else {
            return div().into_any_element();
        };
        let window_width = f32::from(window.viewport_size().width);
        let fit = rows_shown(f32::from(window.viewport_size().height), ROWS_SHOWN);
        let width = (WIDTH * text_scale()).min(window_width - 16.);
        let count = list.found.hits.len();
        let total = list.found.total;
        let typed = !list.query.trim().is_empty();
        let place = self.scan.as_deref().map(find::place_name);
        let scanning = self.scanning.is_some();

        let rows = uniform_list(
            "found",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let Some(list) = &this.find else {
                    return Vec::new();
                };
                range
                    .map(|index| {
                        let hit = &list.found.hits[index];
                        let on_cursor = index == list.cursor;
                        let marked = this.marked_paths.contains(&hit.path);
                        let name = hit.name.to_string();
                        let inside = hit
                            .path
                            .parent()
                            .map(|parent| parent.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        // What the name and the size leave of the row, in
                        // characters of the smaller text.
                        let name_width = (name.chars().count() as f32 * 7.2).min(NAME_W);
                        let room = ((unscaled(width) - 142. - name_width) / 6.4) as usize;
                        let (glyph, colour) = match (hit.is_dir, on_cursor) {
                            (true, true) => ("icons/folder.svg", ON_BONE),
                            (true, false) => ("icons/folder.svg", TEXT_2),
                            (false, true) => (hit.category.icon(), ON_BONE),
                            (false, false) => (hit.category.icon(), hit.category.color()),
                        };
                        let quiet = match (marked, on_cursor) {
                            (true, true) => DANGER_ON_BONE,
                            (true, false) => DANGER,
                            (false, true) => ON_BONE_2,
                            (false, false) => TEXT_2,
                        };
                        list_item(
                            div()
                                .id(("found", index))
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
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.show_found(index);
                                    cx.notify();
                                }))
                                .child(icon(glyph, 16., colour))
                                .child(clipped(name).flex_none().max_w(scaled(NAME_W)))
                                .when(marked, |row| {
                                    row.child(icon("icons/trash-2.svg", 12., quiet))
                                })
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
                                        .w(scaled(SIZE_W))
                                        .flex_none()
                                        .flex()
                                        .justify_end()
                                        .text_size(scaled(12.))
                                        .text_color(c(quiet))
                                        .child(format_size(hit.size)),
                                ),
                        )
                    })
                    .collect()
            }),
        )
        .track_scroll(&list.scroll)
        .w_full()
        .h(px(count.min(fit) as f32 * row_h()));

        let prompt = match &place {
            Some(place) => tf!("Find in {}: type part of a name", place),
            None => t("Find a file: type part of its name").to_string(),
        };
        let tally = match (total, scanning) {
            (0, _) => String::new(),
            (total, _) if total > SHOWN_MAX => {
                tf!(
                    "{} of {}",
                    format_count(count as u64),
                    format_count(total as u64)
                )
            }
            (total, true) => tf!("{} so far", format_count(total as u64)),
            (total, false) => tf!("{} found", format_count(total as u64)),
        };
        let found_all = list.is_answered() && typed && count == 0;

        div()
            .id("find-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.find = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("find-panel")
                    .occlude()
                    .absolute()
                    .top(px(title_bar_h() + toolbar_h() + 8.))
                    .left(px(((window_width - width) / 2.).max(8.)))
                    .w(px(width))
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
                            .h(scaled(30.))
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
                                    .child(div().w(px(1.)).h(scaled(16.)).flex_none().bg(c(BONE)))
                                    .child(clipped(prompt).text_color(c(TEXT_3)))
                            } else {
                                editing(&list.query, list.query.len(), None)
                            })
                            .when(!tally.is_empty(), |field| {
                                field.child(
                                    div()
                                        .flex_none()
                                        .text_size(scaled(12.))
                                        .text_color(c(TEXT_3))
                                        .child(tally),
                                )
                            }),
                    )
                    .map(|panel| match &place {
                        None if scanning => panel.child(
                            div()
                                .px(px(8.))
                                .pb(px(4.))
                                .text_color(c(TEXT_3))
                                .child(t("Scanning. What it finds shows here as it goes.")),
                        ),
                        None => {
                            let drive = self.place_to_find_in();
                            let fast = self
                                .drives
                                .iter()
                                .any(|known| known.root == drive && known.has_file_table)
                                .then(|| drive.clone());
                            let label = tf!("Scan {}", drive.display());
                            panel.child(
                                div()
                                    .px(px(8.))
                                    .pb(px(4.))
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        clipped(
                                            t("Nothing is scanned yet, so there is nothing to look in."),
                                        )
                                        .flex_1()
                                        .text_color(c(TEXT_2)),
                                    )
                                    .when_some(fast, |row, drive| {
                                        row.child(
                                            button(
                                                "find-fast-scan",
                                                t("Fast scan"),
                                                ButtonKind::Plain,
                                                false,
                                            )
                                            .on_click(cx.listener(
                                                move |this, _: &ClickEvent, _, cx| {
                                                    this.start_fast_scan(drive.clone(), cx);
                                                    cx.notify();
                                                },
                                            )),
                                        )
                                    })
                                    .child(
                                        button("find-scan", label, ButtonKind::Primary, false)
                                            .on_click(cx.listener(
                                                move |this, _: &ClickEvent, _, cx| {
                                                    this.start_scan(drive.clone(), cx);
                                                    cx.notify();
                                                },
                                            )),
                                    ),
                            )
                        }
                        Some(place) if found_all => panel.child(
                            div()
                                .px(px(8.))
                                .pb(px(4.))
                                .text_color(c(TEXT_3))
                                .child(tf!("Nothing in {} has that in its name.", place)),
                        ),
                        Some(_) => panel,
                    })
                    .child(rows),
            )
            .into_any_element()
    }
}
