//! The list of tags, drawn over the window, and the way to it in the rail.

use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, uniform_list,
};

use crate::{
    app::{Estiba, Mode},
    files,
    lang::{t, tf},
    places,
    tags::{Row, Showing},
    theme::*,
    ui::{PICKER_ROWS, PICKER_W, clipped, icon, list_item, picker, rows_shown},
};

const NAME_W: f32 = 280.;

impl Estiba {
    pub fn render_tags(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(list) = &self.tags.list else {
            return div().into_any_element();
        };
        let window_width = f32::from(window.viewport_size().width);
        let fit = rows_shown(f32::from(window.viewport_size().height), PICKER_ROWS);
        let count = list.rows.len();
        let in_hand = match &list.showing {
            Showing::Give(paths) => paths.len(),
            _ => 0,
        };

        let rows = uniform_list(
            "tags",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let Some(list) = &this.tags.list else {
                    return Vec::new();
                };
                range
                    .map(|index| {
                        let on_cursor = index == list.cursor;
                        let (strong, quiet) = if on_cursor {
                            (ON_BONE, ON_BONE_2)
                        } else {
                            (TEXT_2, TEXT_3)
                        };
                        let small = |text: String| {
                            div().flex_1().min_w_0().flex().justify_end().child(
                                clipped(text)
                                    .text_size(scaled(12.))
                                    .line_height(scaled(16.))
                                    .text_color(c(quiet)),
                            )
                        };
                        let row = div()
                            .id(("tag-row", index))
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
                                this.pick_tag_row(index, cx);
                                cx.notify();
                            }));
                        list_item(match &list.rows[index] {
                            Row::New(name) => row
                                .child(icon("icons/plus.svg", 16., strong))
                                .child(clipped(tf!("New tag \u{201c}{}\u{201d}", name))),
                            Row::Tag { name, count } if in_hand > 0 => {
                                // Which of the files in hand have it: all,
                                // some, or none.
                                let (glyph, said) = match *count {
                                    0 => (None, String::new()),
                                    held if held == in_hand => {
                                        (Some("icons/check.svg"), String::new())
                                    }
                                    held => (
                                        Some("icons/minus.svg"),
                                        tf!("{} of {} have it", held, in_hand),
                                    ),
                                };
                                row.child(
                                    div()
                                        .size(scaled(16.))
                                        .flex_none()
                                        .children(glyph.map(|glyph| icon(glyph, 16., strong))),
                                )
                                .child(clipped(name.clone()).flex_none().max_w(scaled(NAME_W)))
                                .child(small(said))
                            }
                            Row::Tag { name, count } => row
                                .child(icon("icons/tag.svg", 16., strong))
                                .child(clipped(name.clone()).flex_none().max_w(scaled(NAME_W)))
                                .child(small(files::plural(*count as u64, "file", "files"))),
                            Row::File(path) => {
                                let name = places::name_of(path);
                                let inside = path
                                    .parent()
                                    .map(|parent| parent.to_string_lossy().into_owned())
                                    .unwrap_or_default();
                                let name_width = (name.chars().count() as f32 * 7.2).min(NAME_W);
                                let room = ((PICKER_W - 72. - name_width) / 6.4) as usize;
                                let category = Category::from_name(&name);
                                row.child(icon(
                                    category.icon(),
                                    16.,
                                    if on_cursor { ON_BONE } else { category.color() },
                                ))
                                .child(clipped(name).flex_none().max_w(scaled(NAME_W)))
                                .child(small(places::tail(&inside, room)))
                            }
                        })
                    })
                    .collect()
            }),
        )
        .track_scroll(&list.scroll)
        .w_full()
        .h(px(count.min(fit) as f32 * row_h()));

        let typed = !list.query.trim().is_empty();
        let (hint, nothing): (SharedString, Option<SharedString>) = match &list.showing {
            Showing::Give(paths) => (
                tf!(
                    "Tag {}: type a name",
                    match paths.as_slice() {
                        [one] => places::name_of(one),
                        many => files::plural(many.len() as u64, "item", "items"),
                    }
                )
                .into(),
                (count == 0).then(|| {
                    t("No tags yet. Type a name and press Enter to make the first.").into()
                }),
            ),
            Showing::All => (
                t("Tags: type part of a name").into(),
                (count == 0).then(|| {
                    if typed {
                        t("No tag has that in its name.").into()
                    } else {
                        t("Nothing is tagged yet. T on a file or a folder gives it a tag.").into()
                    }
                }),
            ),
            Showing::Of(tag) => (
                tf!("Tagged \u{201c}{}\u{201d}: type part of a name", tag).into(),
                (count == 0).then(|| {
                    if typed {
                        t("No file with this tag has that in its name.").into()
                    } else {
                        t("No file has this tag any more.").into()
                    }
                }),
            ),
        };

        picker(
            "tags",
            window_width,
            &list.query,
            hint,
            nothing,
            rows,
            cx.listener(|this, _, _, cx| {
                this.tags.list = None;
                cx.notify();
            }),
        )
        .into_any_element()
    }

    /// The way to the tags in the rail, with how many there are.
    pub fn render_tags_door(&self, narrow: bool, cx: &Context<Self>) -> impl IntoElement {
        let count = self.tags.store.names().len();
        div()
            .id("tags-door")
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
            .hover(|style| style.bg(c(HOVER)))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.mode = Mode::Browse;
                this.toggle_tag_list();
                cx.notify();
            }))
            .child(icon("icons/tag.svg", 16., TEXT_2))
            .when(!narrow, |row| {
                row.child(clipped(t("Tags")).flex_1())
                    .when(count > 0, |row| {
                        row.child(
                            div()
                                .flex_none()
                                .text_size(scaled(12.))
                                .line_height(scaled(16.))
                                .text_color(c(TEXT_2))
                                .child(count.to_string()),
                        )
                    })
            })
    }
}
