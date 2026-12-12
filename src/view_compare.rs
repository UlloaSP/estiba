//! The comparison of two folders, drawn over the window: what differs, which
//! way each difference would be copied, and the buttons that do it.

use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, MouseButton, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, uniform_list,
};

use crate::{
    app::Estiba,
    compare::{Act, Comparison, MOST, Seen, Verdict, Way},
    files::{self, format_count, format_size, format_time},
    places,
    theme::*,
    ui::{ButtonKind, button, clipped, icon, list_item},
};

const WIDTH: f32 = 980.;
const SIDE_W: f32 = 196.;
const ACT_W: f32 = 28.;
const ROWS_MOST: usize = 18;

fn folder_name(path: &std::path::Path) -> String {
    match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => path.to_string_lossy().trim_end_matches('\\').to_string(),
    }
}

/// What there is to say of a row that no copy touches.
fn note(comparison: &Comparison, index: usize) -> Option<&'static str> {
    let verdict = comparison.items()[index].verdict;
    if comparison.left_out.contains(&index) {
        return Some("left out");
    }
    match (verdict, comparison.way) {
        (Verdict::Clash, _) => Some("a file on one side, a folder on the other"),
        (Verdict::Differs, Way::Both) => Some("same date, another size"),
        (Verdict::OnlyRight, Way::ToRight) | (Verdict::OnlyLeft, Way::ToLeft) => {
            Some("stays as it is")
        }
        _ => None,
    }
}

impl Estiba {
    pub fn render_compare(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(comparison) = &self.compare else {
            return div().into_any_element();
        };
        let viewport = window.viewport_size();
        let (window_width, window_height) = (f32::from(viewport.width), f32::from(viewport.height));
        let width = (WIDTH * text_scale()).min(window_width - 32.);
        let top = title_bar_h() + toolbar_h() + 8.;
        let around = 150. * text_scale();
        let room = ((window_height - top - status_h() - around) / row_h()).max(4.) as usize;
        let count = comparison.items().len();
        let shown = count.min(room).min(ROWS_MOST);
        // The path gets what the two sides and the arrow leave of the row.
        let path_room = ((unscaled(width) - 2. * SIDE_W - ACT_W - 300.) / 6.6).max(12.) as usize;

        let rows = uniform_list(
            "compared",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let Some(comparison) = &this.compare else {
                    return Vec::new();
                };
                range
                    .map(|index| {
                        let item = &comparison.items()[index];
                        let on_cursor = index == comparison.cursor;
                        let act = comparison.act_of(index);
                        let is_dir = item.left.or(item.right).is_some_and(|seen| seen.is_dir);
                        let name = item
                            .below
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        let category = Category::from_name(&name);
                        let (glyph, colour) = match (is_dir, on_cursor) {
                            (true, true) => ("icons/folder.svg", ON_BONE),
                            (true, false) => ("icons/folder.svg", TEXT_2),
                            (false, true) => (category.icon(), ON_BONE),
                            (false, false) => (category.icon(), category.color()),
                        };
                        let (strong, quiet, faint) = if on_cursor {
                            (ON_BONE, ON_BONE_2, ON_BONE_2)
                        } else {
                            (TEXT, TEXT_2, TEXT_3)
                        };
                        let newer = match item.verdict {
                            Verdict::LeftNewer => Some(true),
                            Verdict::RightNewer => Some(false),
                            _ => None,
                        };
                        let side = |seen: Option<Seen>, is_left: bool| {
                            let cell = div()
                                .w(scaled(SIDE_W))
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(10.))
                                .text_size(scaled(12.))
                                .line_height(scaled(16.));
                            let Some(seen) = seen else {
                                return cell;
                            };
                            let date = if newer == Some(is_left) {
                                strong
                            } else {
                                quiet
                            };
                            cell.child(
                                div()
                                    .w(scaled(64.))
                                    .flex()
                                    .flex_none()
                                    .justify_end()
                                    .text_color(c(quiet))
                                    .child(
                                        if seen.is_dir
                                            && item.left.is_some()
                                            && item.right.is_some()
                                        {
                                            String::new()
                                        } else {
                                            format_size(seen.size)
                                        },
                                    ),
                            )
                            .child(
                                clipped(
                                    if seen.is_dir && item.left.is_some() && item.right.is_some() {
                                        "Folder".to_string()
                                    } else {
                                        format_time(seen.modified)
                                    },
                                )
                                .flex_1()
                                .text_color(c(date)),
                            )
                        };
                        let arrow = match act {
                            Act::ToRight => icon("icons/arrow-right.svg", 14., strong),
                            Act::ToLeft => icon("icons/arrow-left.svg", 14., strong),
                            Act::Nothing => icon("icons/minus.svg", 14., faint).opacity(0.6),
                        };
                        list_item(
                            div()
                                .id(("compared", index))
                                .h(px(row_h()))
                                .px(px(8.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .rounded(px(3.))
                                .when(on_cursor, |row| row.bg(c(BONE)).text_color(c(ON_BONE)))
                                .when(!on_cursor, |row| row.hover(|style| style.bg(c(HOVER))))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    if let Some(comparison) = &mut this.compare {
                                        comparison.cursor = index;
                                    }
                                    cx.notify();
                                }))
                                .child(icon(glyph, 16., colour))
                                .child(
                                    clipped(places::tail(
                                        &item.below.to_string_lossy(),
                                        path_room.max(name.chars().count()),
                                    ))
                                    .flex_none()
                                    .max_w(px(width - (2. * SIDE_W + ACT_W) * text_scale() - 110.)),
                                )
                                .child(div().flex_1().min_w_0().flex().justify_end().children(
                                    note(comparison, index).map(|note| {
                                        clipped(note)
                                            .text_size(scaled(12.))
                                            .line_height(scaled(16.))
                                            .text_color(c(faint))
                                    }),
                                ))
                                .child(side(item.left, true))
                                .child(
                                    div()
                                        .id(("compare-act", index))
                                        .w(scaled(ACT_W))
                                        .h(scaled(22.))
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .justify_center()
                                        .rounded(px(3.))
                                        .cursor_pointer()
                                        .when(!on_cursor, |cell| {
                                            cell.hover(|style| style.bg(c(RAISED)))
                                        })
                                        .on_click(cx.listener(
                                            move |this, _: &ClickEvent, _, cx| {
                                                this.leave_out_of_compare(index);
                                                cx.notify();
                                            },
                                        ))
                                        .child(arrow),
                                )
                                .child(side(item.right, false)),
                        )
                    })
                    .collect()
            }),
        )
        .track_scroll(&comparison.scroll)
        .w_full()
        .h(px(shown as f32 * row_h()));

        let ways = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .children(Way::ALL.into_iter().enumerate().map(|(index, way)| {
                let on = way == comparison.way;
                div()
                    .id(("compare-way", index))
                    .h(scaled(22.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .rounded(px(3.))
                    .cursor_pointer()
                    .text_size(scaled(12.))
                    .line_height(scaled(16.))
                    .text_color(c(if on { TEXT } else { TEXT_3 }))
                    .when(on, |label| label.bg(c(RAISED)))
                    .hover(|style| style.text_color(c(TEXT)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.set_compare_way(way);
                        cx.notify();
                    }))
                    .child(way.label())
            }));

        let said = match &comparison.compared {
            None => format!(
                "Looking through both folders, {} checked",
                format_count(
                    comparison
                        .progress
                        .looked
                        .load(std::sync::atomic::Ordering::Relaxed)
                )
            ),
            Some(compared) => {
                let of = |verdicts: &[Verdict]| {
                    compared
                        .items
                        .iter()
                        .filter(|item| verdicts.contains(&item.verdict))
                        .count() as u64
                };
                let mut parts = Vec::new();
                let mut say = |count: u64, what: &str| {
                    if count > 0 {
                        parts.push(format!("{} {what}", format_count(count)));
                    }
                };
                say(of(&[Verdict::OnlyLeft]), "only on the left");
                say(of(&[Verdict::OnlyRight]), "only on the right");
                say(
                    of(&[
                        Verdict::LeftNewer,
                        Verdict::RightNewer,
                        Verdict::Differs,
                        Verdict::Clash,
                    ]),
                    "different",
                );
                say(compared.same, "the same");
                if compared.cut {
                    parts.insert(0, format!("The first {}", format_count(MOST as u64)));
                }
                parts.join(", ")
            }
        };

        let (to_right, to_left) = (comparison.tally(true), comparison.tally(false));
        let going = to_right.0 + to_left.0;
        let extras = comparison.extras().len();
        let over_newer = to_right.2 + to_left.2;
        let passed = comparison
            .compared
            .as_ref()
            .map_or(0, |compared| compared.links + compared.closed);
        let mut under = Vec::new();
        if going > 0 {
            under.push("What a copy takes the place of goes to the Recycle Bin.".to_string());
        }
        if passed > 0 {
            under.push(format!(
                "{} left out: links, and folders that would not open.",
                files::plural(passed, "place", "places")
            ));
        }
        let copy_label = format!(
            "Copy {}, {}",
            files::plural(going as u64, "item", "items"),
            format_size(to_right.1 + to_left.1)
        );
        let done = comparison.compared.is_some();
        let alike = done && count == 0;

        div()
            .id("compare-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.compare = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("compare-panel")
                    .occlude()
                    .absolute()
                    .top(px(top))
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
                            .px(px(8.))
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(12.))
                            .child(icon("icons/arrow-left-right.svg", 14., TEXT_2))
                            .child(ways)
                            .child(
                                div().flex_1().min_w_0().flex().justify_end().child(
                                    clipped(said)
                                        .text_size(scaled(12.))
                                        .line_height(scaled(16.))
                                        .text_color(c(TEXT_3)),
                                ),
                            ),
                    )
                    .when(count > 0, |panel| {
                        let over = |path: &std::path::Path| {
                            div()
                                .w(scaled(SIDE_W))
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(6.))
                                .child(icon("icons/folder.svg", 12., TEXT_3))
                                .child(clipped(folder_name(path)))
                        };
                        panel
                            .child(
                                div()
                                    .h(scaled(24.))
                                    .px(px(8.))
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(px(8.))
                                    .border_b_1()
                                    .border_color(c(LINE))
                                    .text_size(scaled(12.))
                                    .line_height(scaled(16.))
                                    .text_color(c(TEXT_3))
                                    .child(div().flex_1())
                                    .child(over(&comparison.left))
                                    .child(div().w(scaled(ACT_W)).flex_none())
                                    .child(over(&comparison.right)),
                            )
                            .child(div().pt(px(4.)).child(rows))
                    })
                    .when(alike, |panel| {
                        panel.child(
                            div()
                                .px(px(8.))
                                .py(px(6.))
                                .text_color(c(TEXT_2))
                                .child("The two folders hold the same files."),
                        )
                    })
                    .when(done && !alike, |panel| {
                        panel.child(
                            div()
                                .mt(px(6.))
                                .pt(px(8.))
                                .px(px(8.))
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(8.))
                                .border_t_1()
                                .border_color(c(LINE))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .text_size(scaled(12.))
                                        .line_height(scaled(16.))
                                        .text_color(c(TEXT_2))
                                        .when(over_newer > 0, |line| {
                                            line.child(icon("icons/triangle-alert.svg", 14., TEXT))
                                                .child(div().flex_none().text_color(c(TEXT)).child(
                                                    format!(
                                                        "{} newer than what takes {} place.",
                                                        if over_newer == 1 {
                                                            "1 file is".to_string()
                                                        } else {
                                                            format!(
                                                                "{} files are",
                                                                format_count(over_newer as u64)
                                                            )
                                                        },
                                                        if over_newer == 1 {
                                                            "its"
                                                        } else {
                                                            "their"
                                                        }
                                                    ),
                                                ))
                                        })
                                        .child(clipped(under.join(" "))),
                                )
                                .when(extras > 0, |foot| {
                                    foot.child(
                                        button(
                                            "compare-mark",
                                            format!(
                                                "Mark the {} only on the {} for deletion",
                                                format_count(extras as u64),
                                                if comparison.way == Way::ToRight {
                                                    "right"
                                                } else {
                                                    "left"
                                                }
                                            ),
                                            ButtonKind::Plain,
                                            false,
                                        )
                                        .on_click(
                                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                                this.mark_compare_extras(cx);
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                })
                                .when(going > 0, |foot| {
                                    foot.child(
                                        button(
                                            "compare-copy",
                                            copy_label,
                                            ButtonKind::Primary,
                                            false,
                                        )
                                        .on_click(
                                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                                this.copy_compared(cx);
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                }),
                        )
                    }),
            )
            .into_any_element()
    }
}
