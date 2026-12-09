//! Browse mode: parent column, current column, preview.

use std::rc::Rc;

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ObjectFit, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    StyledImage, div, img, prelude::FluentBuilder, px, relative, uniform_list,
};

use crate::{
    app::{Estiba, Input, InputKind, Preview},
    files::{self, Entry, SortKey, format_size, format_time},
    theme::*,
    ui::{ButtonKind, button, clipped, editing, icon},
    view_shell::share_meter,
};

#[derive(Clone, Copy, PartialEq)]
enum RowState {
    Rest,
    /// Cursor in the column that has the keyboard.
    Cursor,
    /// Cursor in a column that does not: the folder you are inside.
    Trail,
}

struct RowData<'a> {
    entry: &'a Entry,
    size: Option<u64>,
    total: u64,
    state: RowState,
    selected: bool,
    marked: bool,
    /// Waiting on the clipboard to be moved.
    cut: bool,
    /// Shown in place of the meter and the size: the date, when that is the
    /// order.
    detail: Option<String>,
    /// The name is being edited.
    rename: Option<&'a Input>,
}

impl<'a> RowData<'a> {
    fn plain(entry: &'a Entry, size: Option<u64>, total: u64, state: RowState) -> Self {
        RowData {
            entry,
            size,
            total,
            state,
            selected: false,
            marked: false,
            cut: false,
            detail: None,
            rename: None,
        }
    }
}

fn entry_icon(entry: &Entry, open: bool) -> &'static str {
    match (entry.is_dir, open) {
        (true, true) => "icons/folder-open.svg",
        (true, false) => "icons/folder.svg",
        (false, _) => entry.category.icon(),
    }
}

fn entry_row(data: RowData) -> gpui::Div {
    let RowData {
        entry,
        size,
        total,
        state,
        selected,
        marked,
        cut,
        detail,
        rename,
    } = data;
    let on_bone = state == RowState::Cursor;
    let name_color = match (on_bone, entry.hidden) {
        (true, _) => ON_BONE,
        (false, true) => TEXT_2,
        (false, false) => TEXT,
    };
    let icon_color = match (on_bone, entry.is_dir) {
        (true, _) => ON_BONE,
        (false, true) => TEXT_2,
        (false, false) => entry.category.color(),
    };
    let danger = if on_bone { DANGER_ON_BONE } else { DANGER };
    let size_color = match (marked, on_bone) {
        (true, _) => danger,
        (false, true) => ON_BONE_2,
        (false, false) => TEXT_2,
    };
    let fill = if entry.is_dir {
        FOLDER_METER
    } else {
        entry.category.color()
    };
    let by_date = detail.is_some();

    div()
        .h(px(ROW_H))
        .mx(px(4.))
        .pl(px(4.))
        .pr(px(10.))
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded(px(3.))
        .map(|row| match (state, selected) {
            (RowState::Cursor, true) => row.bg(c(BONE)).border_2().border_color(c(SELECT_2)),
            (RowState::Cursor, false) => row.bg(c(BONE)),
            (_, true) => row.bg(c(SELECT)),
            (RowState::Trail, false) => row.bg(c(TRAIL)),
            (RowState::Rest, false) => row.hover(|style| style.bg(c(HOVER))),
        })
        .child(div().w(px(12.)).flex_none().when(marked, |gutter| {
            gutter.child(icon("icons/trash-2.svg", 12., danger))
        }))
        .child(
            icon(
                entry_icon(entry, state == RowState::Trail && rename.is_none()),
                16.,
                icon_color,
            )
            .when(cut, |icon| icon.opacity(0.45)),
        )
        .child(match rename {
            Some(input) => div()
                .flex_1()
                .min_w_0()
                .h(px(22.))
                .px(px(5.))
                .flex()
                .items_center()
                .rounded(px(3.))
                .bg(c(HOLD))
                .border_1()
                .border_color(c(BONE))
                .text_color(c(TEXT))
                .child(editing(&input.text, input.caret, input.selection())),
            None => clipped(entry.name.clone())
                .flex_1()
                .text_color(c(name_color))
                .when(cut, |name| name.opacity(0.45)),
        })
        .when_some(detail.filter(|_| rename.is_none()), |row, detail| {
            row.child(
                div()
                    .flex_none()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(c(size_color))
                    .child(detail),
            )
        })
        .when(size.is_some() && rename.is_none() && !by_date, |row| {
            row.child(share_meter(size, total, fill, on_bone)).child(
                div()
                    .w(px(64.))
                    .flex_none()
                    .flex()
                    .justify_end()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(c(size_color))
                    .child(size.map(format_size).unwrap_or_default()),
            )
        })
}

fn message(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .size_full()
        .p(px(24.))
        .flex()
        .items_center()
        .justify_center()
        .text_color(c(TEXT_3))
        .child(text.into())
}

impl Estiba {
    pub fn render_browse(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = self.tab();
        let typing = self.input.is_some();

        let parent = if tab.parent.is_empty() {
            message("This is the top of the drive.").into_any_element()
        } else {
            uniform_list(
                "parent-column",
                tab.parent.len(),
                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                    let tab = this.tab();
                    let parent = tab.parent.clone();
                    let cursor = tab.parent_cursor;
                    range
                        .map(|index| {
                            let entry = &parent[index];
                            let path = entry.path.clone();
                            let is_dir = entry.is_dir;
                            div()
                                .id(("parent-row", index))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    if is_dir {
                                        this.navigate(path.clone(), None);
                                    } else if let Some(folder) = path.parent() {
                                        this.navigate(folder.to_path_buf(), Some(path.clone()));
                                    }
                                    cx.notify();
                                }))
                                .child(entry_row(RowData {
                                    marked: this.is_marked(&entry.path),
                                    ..RowData::plain(
                                        entry,
                                        None,
                                        0,
                                        if cursor == Some(index) {
                                            RowState::Trail
                                        } else {
                                            RowState::Rest
                                        },
                                    )
                                }))
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&tab.parent_scroll)
            .size_full()
            .into_any_element()
        };

        let current = if let Some(error) = &tab.error {
            message(error.clone()).into_any_element()
        } else if tab.view.is_empty() {
            message(if tab.filter.is_empty() {
                "This folder is empty.".to_string()
            } else {
                format!("Nothing here matches \u{201c}{}\u{201d}.", tab.filter)
            })
            .into_any_element()
        } else {
            uniform_list(
                "current-column",
                tab.view.len(),
                cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                    let tab = this.tab();
                    let entries = tab.entries.clone();
                    let renaming = this
                        .input
                        .as_ref()
                        .filter(|input| input.kind == InputKind::Rename);
                    let cut = this.clipboard.as_ref().filter(|clip| clip.cut);
                    range
                        .map(|position| {
                            let index = tab.view[position];
                            let entry = &entries[index];
                            let path = entry.path.clone();
                            div()
                                .id(("row", position))
                                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                    this.input = None;
                                    this.set_cursor(position);
                                    if event.click_count() >= 2 {
                                        this.open_current(cx);
                                    }
                                    cx.notify();
                                }))
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        this.set_cursor(position);
                                        if !this.tab().selected.contains(&path) {
                                            this.tab_mut().selected.clear();
                                        }
                                        this.open_menu(
                                            f32::from(event.position.x),
                                            f32::from(event.position.y),
                                        );
                                        cx.notify();
                                    }),
                                )
                                .child(entry_row(RowData {
                                    entry,
                                    size: tab.sizes[index],
                                    total: tab.folder_total,
                                    state: if position == tab.cursor && !typing {
                                        RowState::Cursor
                                    } else if position == tab.cursor {
                                        RowState::Trail
                                    } else {
                                        RowState::Rest
                                    },
                                    selected: tab.selected.contains(&entry.path),
                                    marked: this.is_marked(&entry.path),
                                    cut: cut.is_some_and(|clip| clip.paths.contains(&entry.path)),
                                    detail: (this.sort == SortKey::Date)
                                        .then(|| files::format_date(entry.modified)),
                                    rename: renaming.filter(|_| position == tab.cursor),
                                }))
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&tab.scroll)
            .size_full()
            .into_any_element()
        };

        let head = || {
            div()
                .h(px(COLUMN_HEAD_H))
                .px(px(8.))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(2.))
                .border_b_1()
                .border_color(c(LINE))
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(c(TEXT_3))
        };
        let column = |head: gpui::Div, list: AnyElement| {
            div()
                .h_full()
                .flex()
                .flex_col()
                .border_r_1()
                .border_color(c(LINE))
                .child(head)
                .child(div().flex_1().min_h_0().py(px(4.)).child(list))
        };

        let sorts = SortKey::ALL.into_iter().enumerate().map(|(index, key)| {
            let on = key == self.sort;
            div()
                .id(("sort", index))
                .h(px(20.))
                .px(px(6.))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(3.))
                .rounded(px(3.))
                .cursor_pointer()
                .when(on, |label| label.text_color(c(TEXT)))
                .hover(|style| style.bg(c(HOVER)).text_color(c(TEXT)))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.set_sort(key, cx);
                    cx.notify();
                }))
                .child(key.label())
                .when(on, |label| {
                    label.child(icon(
                        if self.sort_descending {
                            "icons/arrow-down.svg"
                        } else {
                            "icons/arrow-up.svg"
                        },
                        12.,
                        TEXT_2,
                    ))
                })
        });
        let parent_name = tab
            .dir
            .parent()
            .map(|parent| match parent.file_name() {
                Some(name) => name.to_string_lossy().into_owned(),
                None => parent.to_string_lossy().trim_end_matches('\\').to_string(),
            })
            .unwrap_or_default();

        div()
            .size_full()
            .flex()
            .child(
                column(head().child(clipped(parent_name).px(px(6.))), parent)
                    .w(relative(0.2))
                    .min_w(px(150.)),
            )
            .child(
                column(
                    head().children(sorts).child(div().flex_1()).child(
                        div()
                            .id("new-folder")
                            .size(px(22.))
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .rounded(px(3.))
                            .cursor_pointer()
                            .hover(|style| style.bg(c(RAISED)))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.new_folder(cx);
                                cx.notify();
                            }))
                            .child(icon("icons/folder-plus.svg", 14., TEXT_2)),
                    ),
                    current,
                )
                .id("current-pane")
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        this.tab_mut().selected.clear();
                        this.open_menu(f32::from(event.position.x), f32::from(event.position.y));
                        cx.notify();
                    }),
                )
                .w(relative(0.36))
                .min_w(px(290.))
                .flex_none(),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(280.))
                    .h_full()
                    .overflow_hidden()
                    .child(self.render_preview(cx)),
            )
    }

    fn render_preview(&self, cx: &mut Context<Self>) -> AnyElement {
        let tab = self.tab();
        let Some(entry) = tab.current() else {
            return div().into_any_element();
        };
        let size = tab.view.get(tab.cursor).and_then(|&index| tab.sizes[index]);
        let scanned = self
            .scan
            .as_ref()
            .and_then(|scan| scan.find(&entry.path).map(|node| (scan.clone(), node)));

        let title = div()
            .text_size(px(15.))
            .line_height(px(20.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(entry.name.clone());

        let mut facts: Vec<(&'static str, String)> = Vec::new();
        let kind = if entry.is_dir {
            "Folder".to_string()
        } else {
            match entry.name.rsplit_once('.') {
                Some((stem, extension)) if !stem.is_empty() => {
                    format!("{} file", extension.to_uppercase())
                }
                _ => "File".to_string(),
            }
        };
        facts.push(("Type", kind));
        if let Some(size) = size {
            facts.push((
                "Size",
                format!(
                    "{} ({} bytes)",
                    format_size(size),
                    files::format_count(size)
                ),
            ));
        }
        if let Some((scan, node)) = &scanned
            && entry.is_dir
        {
            facts.push((
                "In total",
                files::plural(scan.node(*node).files, "file", "files"),
            ));
        }
        if entry.modified.is_some() {
            facts.push(("Modified", format_time(entry.modified)));
        }
        let fact_list = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .children(facts.into_iter().map(|(label, value)| {
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        div()
                            .w(px(104.))
                            .flex_none()
                            .text_color(c(TEXT_3))
                            .child(label),
                    )
                    .child(clipped(value).flex_1())
            }));

        let path = entry.path.clone();
        let open_button = button("preview-open", "Open", ButtonKind::Plain, false).on_click(
            cx.listener(move |_, _: &ClickEvent, _, cx| {
                cx.open_with_system(&path);
            }),
        );
        let folder_path = entry.path.clone();
        let reveal_button = button(
            "preview-reveal",
            "Show in Explorer",
            ButtonKind::Plain,
            false,
        )
        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
            cx.reveal_path(&folder_path);
        }));
        let actions = div()
            .flex()
            .gap(px(8.))
            .child(open_button)
            .child(reveal_button);

        let frame = div()
            .size_full()
            .px(px(20.))
            .pt(px(16.))
            .pb(px(12.))
            .flex()
            .flex_col()
            .gap(px(14.));

        match &tab.preview {
            Preview::Empty => div().into_any_element(),
            Preview::Image => frame
                .child(
                    div()
                        .flex_1()
                        .min_h(px(120.))
                        .rounded(px(4.))
                        .bg(c(CHROME))
                        .overflow_hidden()
                        .child(
                            img(entry.path.clone())
                                .size_full()
                                .object_fit(ObjectFit::Contain)
                                .with_fallback(|| {
                                    message("This image could not be decoded.").into_any_element()
                                }),
                        ),
                )
                .child(title)
                .child(fact_list)
                .child(actions)
                .into_any_element(),
            Preview::Text { lines, truncated } => {
                let lines = lines.clone();
                let count = lines.len();
                frame
                    .child(title)
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(c(TEXT_3))
                            .child(format!(
                                "{}, modified {}",
                                size.map(format_size).unwrap_or_default(),
                                format_time(entry.modified)
                            ))
                            .child(if *truncated {
                                format!("First {count} lines")
                            } else {
                                files::plural(count as u64, "line", "lines")
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .py(px(8.))
                            .rounded(px(4.))
                            .bg(c(CHROME))
                            .font_family(MONO_FONT)
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .child(
                                uniform_list("text-preview", count, move |range, _, _| {
                                    range
                                        .map(|index| {
                                            crate::ui::list_item(
                                                div()
                                                    .h(px(18.))
                                                    .flex()
                                                    .child(
                                                        div()
                                                            .w(px(38.))
                                                            .pr(px(10.))
                                                            .flex_none()
                                                            .flex()
                                                            .justify_end()
                                                            .text_color(c(GUTTER_TEXT))
                                                            .child((index + 1).to_string()),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .overflow_hidden()
                                                            .whitespace_nowrap()
                                                            .child(lines[index].clone()),
                                                    ),
                                            )
                                        })
                                        .collect::<Vec<_>>()
                                })
                                .size_full(),
                            ),
                    )
                    .into_any_element()
            }
            Preview::Folder { entries, error } => {
                let folders = entries.iter().filter(|child| child.is_dir).count() as u64;
                let file_count = entries.len() as u64 - folders;
                let contains = format!(
                    "{}, {}",
                    files::plural(folders, "folder", "folders"),
                    files::plural(file_count, "file", "files")
                );
                let big_size = scanned
                    .as_ref()
                    .map(|(scan, node)| format_size(scan.node(*node).size));
                let split = scanned.as_ref().and_then(|(scan, node)| {
                    let info = scan.node(*node);
                    let by_category = info.by_category.as_ref()?;
                    (info.size > 0).then_some((**by_category, info.size))
                });
                let children = self.folder_children(entries, scanned.as_ref());
                let total: u64 = children.iter().filter_map(|(_, size)| *size).sum();
                let listed = children.len();

                frame
                    .child(title)
                    .when_some(big_size, |frame, size| {
                        frame.child(
                            div()
                                .text_size(px(28.))
                                .line_height(px(31.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(size),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .w(px(104.))
                                            .flex_none()
                                            .text_color(c(TEXT_3))
                                            .child("Contains"),
                                    )
                                    .child(clipped(contains)),
                            )
                            .child(fact_list),
                    )
                    .when_some(split, |frame, (by_category, size)| {
                        frame.child(category_split(&by_category, size))
                    })
                    .child(match error {
                        Some(error) => message(error.clone()).into_any_element(),
                        None if listed == 0 => message("This folder is empty.").into_any_element(),
                        None => div()
                            .flex_1()
                            .min_h_0()
                            .mx(px(-8.))
                            .child(
                                uniform_list("folder-preview", listed, move |range, _, _| {
                                    range
                                        .map(|index| {
                                            let (entry, size) = &children[index];
                                            crate::ui::list_item(entry_row(RowData::plain(
                                                entry,
                                                *size,
                                                total,
                                                RowState::Rest,
                                            )))
                                        })
                                        .collect::<Vec<_>>()
                                })
                                .size_full(),
                            )
                            .into_any_element(),
                    })
                    .into_any_element()
            }
            Preview::Other => frame
                .justify_center()
                .items_center()
                .child(
                    div()
                        .size(px(56.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(c(LINE_2))
                        .child(icon(entry.category.icon(), 24., entry.category.color())),
                )
                .child(title)
                .child(
                    div()
                        .text_color(c(TEXT_2))
                        .child(match entry.name.rsplit_once('.') {
                            Some((stem, extension)) if !stem.is_empty() => {
                                format!("No preview for .{} files yet.", extension.to_lowercase())
                            }
                            _ => "No preview for this file.".to_string(),
                        }),
                )
                .child(div().w(px(320.)).child(fact_list))
                .child(actions)
                .into_any_element(),
        }
    }

    /// What the folder preview lists: with a scan, the largest things inside;
    /// without one, the contents in their usual order.
    fn folder_children(
        &self,
        entries: &Rc<Vec<Entry>>,
        scanned: Option<&(std::sync::Arc<crate::scan::Scan>, u32)>,
    ) -> Rc<Vec<(Entry, Option<u64>)>> {
        let mut children: Vec<(Entry, Option<u64>)> = match scanned {
            Some((scan, node)) => {
                let sizes: std::collections::HashMap<String, u64> = scan
                    .node(*node)
                    .children
                    .iter()
                    .map(|&child| scan.node(child))
                    .map(|child| (child.name.to_lowercase(), child.size))
                    .collect();
                entries
                    .iter()
                    .map(|entry| {
                        let size = sizes
                            .get(&entry.name.to_lowercase())
                            .copied()
                            .or((!entry.is_dir).then_some(entry.size));
                        (entry.clone(), size)
                    })
                    .collect()
            }
            None => entries
                .iter()
                .map(|entry| (entry.clone(), (!entry.is_dir).then_some(entry.size)))
                .collect(),
        };
        if scanned.is_some() {
            children.sort_by_key(|child| std::cmp::Reverse(child.1));
        }
        Rc::new(children)
    }
}

/// A bar split by category, with a legend for the five largest.
pub fn category_split(by_category: &[u64; CATEGORY_COUNT], total: u64) -> impl IntoElement {
    let mut parts: Vec<(Category, u64)> = Category::ALL
        .into_iter()
        .map(|category| (category, by_category[category as usize]))
        .filter(|&(_, bytes)| bytes > 0)
        .collect();
    parts.sort_by_key(|part| std::cmp::Reverse(part.1));

    let bar = div()
        .h(px(10.))
        .w_full()
        .flex()
        .gap(px(1.))
        .rounded(px(2.))
        .overflow_hidden()
        .children(parts.iter().map(|&(category, bytes)| {
            div()
                .h_full()
                .min_w(px(1.))
                .w(relative(bytes as f32 / total as f32))
                .bg(c(category.color()))
        }));
    let legend = div()
        .flex()
        .flex_wrap()
        .gap_x(px(14.))
        .gap_y(px(4.))
        .text_size(px(12.))
        .line_height(px(16.))
        .children(parts.iter().take(5).map(|&(category, bytes)| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(div().size(px(8.)).rounded(px(2.)).bg(c(category.color())))
                .child(category.label())
                .child(div().text_color(c(TEXT_2)).child(format_size(bytes)))
        }));
    div().flex().flex_col().gap(px(8.)).child(bar).child(legend)
}
