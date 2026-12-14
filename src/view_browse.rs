//! Browse mode: the folder as a list beside its parent, as a list with
//! columns, or as thumbnails, and the preview.

use std::{
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gpui::ListHorizontalSizingBehavior;
use gpui::{
    AnyElement, BorderStyle, Bounds, ClickEvent, Context, CursorStyle, DispatchPhase,
    ExternalPaths, FontWeight, HighlightStyle, HitboxBehavior, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, ParentElement, Pixels,
    RenderImage, SharedString, Stateful, StatefulInteractiveElement, Styled, StyledImage,
    StyledText, Window, canvas, div, fill, img, list, outline, point, prelude::FluentBuilder, px,
    relative, size, uniform_list,
};

use crate::{
    app::{
        Action, Estiba, Input, InputKind, Media, Preview, Slider, TEXT_AHEAD, last_line,
        page_and_source,
    },
    files::{self, Entry, Layout, SortKey, format_duration, format_size, format_time},
    git,
    lang::{t, tf, tn},
    places,
    preview::PackedState,
    search::What,
    special, sweep, syntax,
    theme::*,
    ui::{ButtonKind, button, clipped, editing, icon, tip, tool_button},
    view_preview::Around,
    view_shell::share_meter,
    view_special::tail,
};

#[derive(Clone, Copy, PartialEq)]
enum RowState {
    Rest,
    /// Cursor in the column that has the keyboard.
    Cursor,
    /// Cursor in a column that does not: the folder you are inside.
    Trail,
}

/// What a row says after the name of something a look below the folder
/// found.
enum Beside {
    /// The folder it is in, from the folder that was looked through.
    In(String),
    /// The line that has the text, and where in it.
    Line(u32, String, Range<usize>),
}

/// How wide a name may be when something is said beside it.
const BESIDE_NAME_W: f32 = 240.;
/// The most of a row its tags take.
const TAGS_W: f32 = 150.;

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
    /// The details layout: whether the date and the type have a column,
    /// each where the pane has room for it.
    details: Option<(bool, bool)>,
    /// The name is being edited.
    rename: Option<&'a Input>,
    beside: Option<Beside>,
    /// What git says of it, in a repository.
    git: Option<git::State>,
    /// Its tags, in one line.
    tags: Option<String>,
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
            details: None,
            rename: None,
            beside: None,
            git: None,
            tags: None,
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
        details,
        rename,
        beside,
        git,
        tags,
    } = data;
    let on_bone = state == RowState::Cursor;
    let beside = beside.filter(|_| rename.is_none());
    let named_beside = beside.is_some();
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
        .h(px(row_h()))
        .mx(px(4.))
        .pl(px(4.))
        .pr(px(10.))
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded(px(3.))
        .cursor_pointer()
        .map(|row| match (state, selected) {
            (RowState::Cursor, true) => row.bg(c(BONE)).border_2().border_color(c(SELECT_2)),
            (RowState::Cursor, false) => row.bg(c(BONE)),
            (_, true) => row.bg(c(SELECT)),
            (RowState::Trail, false) => row.bg(c(TRAIL)),
            (RowState::Rest, false) => row.hover(|style| style.bg(c(HOVER))),
        })
        .child(div().w(scaled(12.)).flex_none().when(marked, |gutter| {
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
                .h(scaled(22.))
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
                .text_color(c(name_color))
                .when(cut, |name| name.opacity(0.45))
                .map(|name| match named_beside {
                    true => name.flex_none().max_w(scaled(BESIDE_NAME_W)),
                    false => name.flex_1(),
                }),
        })
        .when_some(beside, |row, beside| {
            let quiet = if on_bone { ON_BONE_2 } else { TEXT_3 };
            let said = div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .flex_1()
                .text_size(scaled(12.))
                .line_height(scaled(16.))
                .text_color(c(quiet));
            row.child(match beside {
                Beside::In(folder) => said.child(folder),
                Beside::Line(number, text, found) => {
                    let strong = HighlightStyle {
                        color: Some(c(name_color)),
                        font_weight: Some(FontWeight::SEMIBOLD),
                        ..Default::default()
                    };
                    let from = number.to_string().len() + 2;
                    let found = found.start + from..found.end + from;
                    said.child(
                        StyledText::new(format!("{number}  {text}"))
                            .with_highlights([(found, strong)]),
                    )
                }
            })
        })
        .when_some(tags.filter(|_| rename.is_none()), |row, tags| {
            let quiet = if on_bone { ON_BONE_2 } else { TEXT_3 };
            row.child(
                div()
                    .max_w(scaled(TAGS_W))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.))
                    .child(icon("icons/tag.svg", 12., quiet))
                    .child(
                        clipped(tags)
                            .text_size(scaled(12.))
                            .line_height(scaled(16.))
                            .text_color(c(quiet)),
                    ),
            )
        })
        .when_some(git.filter(|_| rename.is_none()), |row, git| {
            row.child(
                div()
                    .w(scaled(10.))
                    .flex_none()
                    .flex()
                    .justify_center()
                    .text_size(scaled(11.))
                    .line_height(scaled(16.))
                    .text_color(c(if on_bone { ON_BONE_2 } else { TEXT_2 }))
                    .child(git.letter()),
            )
        })
        .when(entry.cloud && rename.is_none(), |row| {
            row.child(icon("icons/cloud.svg", 12., size_color))
        })
        .when_some(detail.filter(|_| rename.is_none()), |row, detail| {
            row.child(
                div()
                    .flex_none()
                    .text_size(scaled(12.))
                    .line_height(scaled(16.))
                    .text_color(c(size_color))
                    .child(detail),
            )
        })
        .when_some(details.filter(|_| rename.is_none()), |row, (date, kind)| {
            // Each starts under the name of its order in the head, which is
            // a button with room around its label.
            let cell = |width: f32, text: String| {
                clipped(text)
                    .w(px(width))
                    .pl(px(12.))
                    .flex_none()
                    .text_size(scaled(12.))
                    .line_height(scaled(16.))
                    .text_color(c(size_color))
            };
            row.when(date, |row| {
                row.child(cell(detail_date_w(), format_time(entry.modified)))
            })
            .when(kind, |row| {
                row.child(cell(detail_type_w(), files::kind(entry)))
            })
            // A folder nobody has measured keeps the columns in line.
            .when(size.is_none() && !by_date, |row| {
                row.child(div().w(px(detail_size_w())).flex_none())
            })
        })
        .when(size.is_some() && rename.is_none() && !by_date, |row| {
            row.child(share_meter(size, total, fill, on_bone)).child(
                div()
                    .w(scaled(64.))
                    .flex_none()
                    .flex()
                    .justify_end()
                    .text_size(scaled(12.))
                    .line_height(scaled(16.))
                    .text_color(c(size_color))
                    .child(size.map(format_size).unwrap_or_default()),
            )
        })
}

struct TileData<'a> {
    entry: &'a Entry,
    picture: Option<Arc<RenderImage>>,
    state: RowState,
    selected: bool,
    marked: bool,
    cut: bool,
    rename: Option<&'a Input>,
    git: Option<git::State>,
    tagged: bool,
}

/// An entry of the thumbnail layout: its picture, or its icon when Windows
/// has no picture of it, over its name.
fn entry_tile(data: TileData) -> gpui::Div {
    let TileData {
        entry,
        picture,
        state,
        selected,
        marked,
        cut,
        rename,
        git,
        tagged,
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

    div()
        .h(px(grid_row_h() - 4.))
        .mx(px(2.))
        .p(px(5.))
        .relative()
        .flex()
        .flex_col()
        .gap(px(4.))
        .rounded(px(4.))
        .cursor_pointer()
        .map(|tile| match (state, selected) {
            (RowState::Cursor, true) => tile.bg(c(BONE)).border_2().border_color(c(SELECT_2)),
            (RowState::Cursor, false) => tile.bg(c(BONE)),
            (_, true) => tile.bg(c(SELECT)),
            (RowState::Trail, false) => tile.bg(c(TRAIL)),
            (RowState::Rest, false) => tile.hover(|style| style.bg(c(HOVER))),
        })
        .child(
            div()
                .w_full()
                .h(px(GRID_THUMB_H))
                .flex_none()
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .when(cut, |picture| picture.opacity(0.45))
                .child(match picture {
                    Some(picture) => whole(img(picture)).into_any_element(),
                    None => icon(entry_icon(entry, false), 40., icon_color).into_any_element(),
                }),
        )
        .child(match rename {
            Some(input) => div()
                .w_full()
                .h(scaled(18.))
                .px(px(3.))
                .flex()
                .flex_none()
                .items_center()
                .rounded(px(3.))
                .bg(c(HOLD))
                .border_1()
                .border_color(c(BONE))
                .text_size(scaled(12.))
                .line_height(scaled(16.))
                .text_color(c(TEXT))
                .child(editing(&input.text, input.caret, input.selection())),
            None => clipped(entry.name.clone())
                .w_full()
                .h(scaled(18.))
                .flex_none()
                .text_center()
                .text_size(scaled(12.))
                .line_height(scaled(18.))
                .text_color(c(name_color))
                .when(cut, |name| name.opacity(0.45)),
        })
        .when(marked, |tile| {
            tile.child(
                div()
                    .absolute()
                    .top(px(4.))
                    .left(px(4.))
                    .size(scaled(18.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(3.))
                    .bg(c(HOLD))
                    .child(icon("icons/trash-2.svg", 12., DANGER)),
            )
        })
        .when(entry.cloud, |tile| {
            tile.child(
                div()
                    .absolute()
                    .top(px(4.))
                    .right(px(4.))
                    .size(scaled(18.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(3.))
                    .bg(c(HOLD))
                    .child(icon("icons/cloud.svg", 12., TEXT_2)),
            )
        })
        .when(tagged, |tile| {
            tile.child(
                div()
                    .absolute()
                    .top(px(4.))
                    .left(if marked { px(8.) + scaled(18.) } else { px(4.) })
                    .size(scaled(18.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(3.))
                    .bg(c(HOLD))
                    .child(icon("icons/tag.svg", 12., TEXT_2)),
            )
        })
        .when_some(git, |tile, git| {
            tile.child(
                div()
                    .absolute()
                    .top(px(4.))
                    .right(if entry.cloud {
                        px(8.) + scaled(18.)
                    } else {
                        px(4.)
                    })
                    .size(scaled(18.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(3.))
                    .bg(c(HOLD))
                    .text_size(scaled(11.))
                    .line_height(scaled(16.))
                    .text_color(c(TEXT_2))
                    .child(git.letter()),
            )
        })
}

pub(crate) fn message(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .size_full()
        .p(px(24.))
        .flex()
        .items_center()
        .justify_center()
        .text_color(c(TEXT_3))
        // A long one takes the lines it needs.
        .child(div().min_w_0().text_center().child(text.into()))
}

impl Estiba {
    pub fn render_browse(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = self.tab();
        // The preview alone: the lists are away until `F` or Esc.
        if self.wide && !matches!(tab.preview, Preview::Empty) {
            return div().size_full().child(self.render_preview(cx));
        }

        let parent = if tab.parent.is_empty() {
            message(t("This is the top of the drive.")).into_any_element()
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
                                    git: this.git.state_of(&entry.path),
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

        let head = || {
            div()
                .h(px(column_head_h()))
                .px(px(8.))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(2.))
                .border_b_1()
                .border_color(c(LINE))
                .text_size(scaled(12.))
                .line_height(scaled(16.))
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

        let sort_label =
            |key: SortKey, cx: &mut Context<Self>| self.sort_head(key, key.label(), cx);
        let head_button = |id: &'static str, glyph: &'static str| {
            div()
                .id(id)
                .size(scaled(22.))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .rounded(px(3.))
                .cursor_pointer()
                .hover(|style| style.bg(c(RAISED)))
                .child(icon(glyph, 14., TEXT_2))
        };
        let split = tab.other.is_some();
        // A close button belongs to its side, whichever pane has the keys:
        // pressing it in the pane without them hands them over first.
        let close = |left: bool, cx: &mut Context<Self>| {
            head_button(
                if left {
                    "close-pane-left"
                } else {
                    "close-pane-right"
                },
                "icons/x.svg",
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.close_pane(left);
                cx.notify();
            }))
        };
        let own_side = !(split && tab.other_on_left);
        let (parent_width, left_width, right_width) = self.browse_widths();
        // What the pane with the keys can do: a new folder, the next layout,
        // and the second pane, to open or to close. The Recycle Bin takes
        // no new folder and has one layout.
        let in_bin = self.in_bin();
        let flat = matches!(&tab.sweep, Some(sweep) if sweep.what == What::Everything);
        let own_width = if own_side { left_width } else { right_width };
        let roomy = unscaled(own_width) >= 330.;
        // Only with larger text is a pane too narrow for the four orders:
        // the one in force stays, and the others keep their keys.
        // A language with longer words than English is short of room sooner.
        let letters: usize = SortKey::ALL
            .into_iter()
            .map(|key| key.label().chars().count())
            .sum();
        let cramped = unscaled(own_width) < 240. + (letters as f32 - 16.) * 7.;
        let buttons = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            // The narrowest pane has no room for these two beside the
            // orders. Their keys work in it all the same.
            .when(roomy && !in_bin && !tab.packed, |buttons| {
                buttons
                    .child(
                        head_button("search-below", "icons/folder-search.svg")
                            .when(tab.sweep.is_some() && !flat, |button| button.bg(c(RAISED)))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.edit_search();
                                cx.notify();
                            })),
                    )
                    .child(
                        head_button("flat-view", "icons/list-tree.svg")
                            .when(flat, |button| button.bg(c(RAISED)))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.toggle_flat(cx);
                                cx.notify();
                            })),
                    )
            })
            .when(!in_bin && !tab.packed, |buttons| {
                buttons.child(head_button("new-folder", "icons/folder-plus.svg").on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.new_folder(cx);
                        cx.notify();
                    }),
                ))
            })
            .when(!in_bin, |buttons| {
                buttons.child(
                    head_button(
                        "layout",
                        match tab.layout {
                            Layout::Columns => "icons/columns-3.svg",
                            Layout::Details => "icons/list.svg",
                            Layout::Grid => "icons/layout-grid.svg",
                        },
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.set_layout(this.tab().layout.next(), cx);
                        cx.notify();
                    })),
                )
            })
            .when(split && roomy && !in_bin, |buttons| {
                buttons.child(
                    head_button("compare", "icons/arrow-left-right.svg").on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            this.compare_panes(cx);
                            cx.notify();
                        },
                    )),
                )
            })
            .child(if split {
                close(own_side, cx)
            } else {
                head_button("second-pane", "icons/square-split-horizontal.svg").on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.toggle_second_pane();
                        cx.notify();
                    }),
                )
            });
        // The branch a pane's folder is on, in a repository.
        let branch = |dir: &Path, room: f32| {
            let repo = self.git.repo_of(dir).filter(|repo| !repo.branch.is_empty());
            repo.filter(|_| unscaled(room) >= 400.).map(|repo| {
                div()
                    .min_w_0()
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(icon("icons/git-branch.svg", 12., TEXT_3))
                    .child(clipped(repo.branch_line()))
            })
        };
        let beside_orders = div()
            .flex_1()
            .min_w_0()
            .flex()
            .justify_end()
            .children(branch(&tab.dir, own_width));
        // With room for every column, each order stands over its own.
        let own_head = if in_bin {
            self.bin_head(head(), buttons, own_width, cx)
        } else if tab.layout == Layout::Details && own_width >= detail_type_from() {
            let over = |width: f32| div().w(px(width)).flex().flex_none();
            head()
                .gap(px(8.))
                .child(sort_label(SortKey::Name, cx))
                .child(beside_orders)
                .child(buttons)
                .child(over(detail_date_w()).child(sort_label(SortKey::Date, cx)))
                .child(over(detail_type_w()).child(sort_label(SortKey::Type, cx)))
                .child(
                    over(detail_size_w())
                        .justify_end()
                        .child(sort_label(SortKey::Size, cx)),
                )
        } else {
            head()
                .children(
                    SortKey::ALL
                        .into_iter()
                        .filter(|key| !cramped || *key == self.sort)
                        .map(|key| sort_label(key, cx)),
                )
                .child(beside_orders)
                .child(buttons)
        };
        let pane = |left: bool, head: gpui::Div, cx: &mut Context<Self>| {
            let list = div()
                .size_full()
                .relative()
                .child(self.pane_list(left, cx))
                .when(
                    self.band.as_ref().is_some_and(|band| band.left == left),
                    |list| list.child(self.band_box(cx)),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.focus_pane(left);
                        this.start_band(
                            left,
                            event.position.x.into(),
                            event.position.y.into(),
                            event.modifiers.control,
                        );
                        cx.notify();
                    }),
                )
                .into_any_element();
            let bar = self.sweep_bar(left, cx);
            let list = match bar {
                Some(bar) => div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(bar)
                    .child(div().flex_1().min_h_0().pt(px(4.)).child(list))
                    .into_any_element(),
                None => list,
            };
            column(head, list)
                .id(if left { "pane-left" } else { "pane-right" })
                .drag_over::<ExternalPaths>(|style, _, _, _| style.bg(c(HOVER)))
                .on_drop(cx.listener(move |this, dropped: &ExternalPaths, _, cx| {
                    this.dropped(left, dropped.paths(), cx);
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                        this.focus_pane(left);
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.focus_pane(left);
                        this.tab_mut().selected.clear();
                        this.open_menu(f32::from(event.position.x), f32::from(event.position.y));
                        cx.notify();
                    }),
                )
                .w(px(if left { left_width } else { right_width }))
                .flex_none()
        };
        let preview = div()
            .flex_1()
            .min_w(px(PREVIEW_MIN_W))
            .h_full()
            .overflow_hidden()
            .child(self.render_preview(cx));

        let Some(other) = &tab.other else {
            let list = pane(true, own_head, cx);
            if tab.layout != Layout::Columns {
                return div().size_full().flex().child(list).child(preview);
            }
            let parent_name = tab
                .dir
                .parent()
                .map(|parent| match parent.file_name() {
                    Some(name) => name.to_string_lossy().into_owned(),
                    None => parent.to_string_lossy().trim_end_matches('\\').to_string(),
                })
                .unwrap_or_default();
            return div()
                .size_full()
                .flex()
                .child(
                    column(head().child(clipped(parent_name).px(px(6.))), parent)
                        .w(px(parent_width))
                        .flex_none(),
                )
                .child(list)
                .child(preview);
        };

        // The pane without the keys says which folder it shows, since the
        // path in the toolbar is the other one's.
        let other_head = head()
            .gap(px(6.))
            .pl(px(14.))
            .child(icon("icons/folder.svg", 14., TEXT_3))
            .child(clipped(other.title()).flex_1())
            .children(
                branch(&other.dir, if own_side { right_width } else { left_width })
                    .map(|branch| branch.flex_none().max_w(scaled(160.))),
            )
            .child(close(!own_side, cx));
        let (left_head, right_head) = if tab.other_on_left {
            (other_head, own_head)
        } else {
            (own_head, other_head)
        };
        div()
            .size_full()
            .flex()
            .child(pane(true, left_head, cx))
            .child(pane(false, right_head, cx))
            .child(preview)
    }

    /// The name of an order in the head of a list, which a click orders the
    /// list by. The order in use says which way it runs.
    pub fn sort_head(
        &self,
        key: SortKey,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let on = key == self.sort;
        div()
            .id(("sort", key as usize))
            .h(scaled(20.))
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
            .child(label)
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
    }

    /// The strip over the list of a pane while what was found below its
    /// folder is on show, and over the pane with the keys while what to
    /// look for is typed. A press in the other pane hands it the keys
    /// before anything in its strip is clicked.
    fn sweep_bar(&self, left: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (tab, with_keys) = self.pane(left);
        let typing = self
            .input
            .as_ref()
            .filter(|input| with_keys && input.kind == InputKind::Search);
        let sweep = tab.sweep.as_ref();
        if typing.is_none() && sweep.is_none() {
            return None;
        }
        let what = sweep.map(|sweep| &sweep.what);
        let flat = typing.is_none() && what == Some(&What::Everything);
        let contents = match (typing, what) {
            (None, Some(what)) => matches!(what, What::Contents(_)),
            _ => self.search_contents,
        };
        let said = match sweep.filter(|_| typing.is_none()) {
            Some(sweep) => {
                let progress = &sweep.progress;
                let count = |number: &std::sync::atomic::AtomicU64| {
                    number.load(std::sync::atomic::Ordering::Relaxed)
                };
                let in_cloud = count(&progress.in_cloud);
                if sweep.running {
                    tf!(
                        "Looking, {} checked",
                        files::format_count(count(&progress.looked))
                    )
                } else if progress.full.load(std::sync::atomic::Ordering::Relaxed) {
                    tf!(
                        "The first {}. Narrow it to see the rest.",
                        files::format_count(crate::search::MOST as u64)
                    )
                } else if in_cloud > 0 {
                    tn!(
                        in_cloud,
                        "{} file in the cloud not read",
                        "{} files in the cloud not read"
                    )
                } else {
                    String::new()
                }
            }
            None => String::new(),
        };
        let choice = |id: &'static str, label: &'static str, on: bool, cx: &mut Context<Self>| {
            let to_contents = id == "search-contents";
            div()
                .id(id)
                .h(scaled(20.))
                .px(px(6.))
                .flex()
                .flex_none()
                .items_center()
                .rounded(px(3.))
                .cursor_pointer()
                .text_size(scaled(12.))
                .line_height(scaled(16.))
                .when(on, |choice| choice.bg(c(RAISED)).text_color(c(TEXT)))
                .when(!on, |choice| {
                    choice
                        .text_color(c(TEXT_3))
                        .hover(|style| style.text_color(c(TEXT)))
                })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.set_search_contents(to_contents, cx);
                    cx.notify();
                }))
                .child(label)
        };
        let field = match (typing, what) {
            (Some(input), _) => div()
                .flex_1()
                .min_w_0()
                .h(scaled(22.))
                .px(px(5.))
                .flex()
                .items_center()
                .rounded(px(3.))
                .bg(c(HOLD))
                .border_1()
                .border_color(c(BONE))
                .child(if input.text.is_empty() {
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .child(div().w(px(1.)).h(scaled(16.)).flex_none().bg(c(BONE)))
                        .child(
                            clipped(if contents {
                                t("Text in the files below this folder")
                            } else {
                                t("Part of a name below this folder")
                            })
                            .text_color(c(TEXT_3)),
                        )
                } else {
                    editing(&input.text, input.caret, input.selection())
                })
                .into_any_element(),
            (None, Some(What::Names(text) | What::Contents(text))) => div()
                .id("search-text")
                .flex_1()
                .min_w_0()
                .cursor_pointer()
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.edit_search();
                    cx.notify();
                }))
                .child(clipped(text.clone()))
                .into_any_element(),
            _ => clipped(t("Every file below this folder"))
                .flex_1()
                .into_any_element(),
        };
        Some(
            div()
                .h(scaled(30.))
                .mt(px(-4.))
                .px(px(8.))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .border_b_1()
                .border_color(c(LINE))
                .child(icon(
                    if flat {
                        "icons/list-tree.svg"
                    } else {
                        "icons/folder-search.svg"
                    },
                    14.,
                    TEXT_2,
                ))
                .child(field)
                .when(!said.is_empty(), |bar| {
                    bar.child(
                        div()
                            .flex_none()
                            .text_size(scaled(12.))
                            .line_height(scaled(16.))
                            .text_color(c(TEXT_3))
                            .child(said),
                    )
                })
                .when(!flat, |bar| {
                    bar.child(choice("search-names", t("Names"), !contents, cx))
                        .child(choice("search-contents", t("Contents"), contents, cx))
                })
                .child(
                    div()
                        .id("search-close")
                        .size(scaled(22.))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .rounded(px(3.))
                        .cursor_pointer()
                        .hover(|style| style.bg(c(RAISED)))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.input = None;
                            this.end_sweep(None);
                            cx.notify();
                        }))
                        .child(icon("icons/x.svg", 14., TEXT_2)),
                )
                .into_any_element(),
        )
    }

    /// The box being dragged over a pane. It follows the pointer wherever
    /// it goes while the button is down, and it is drawn once the pointer
    /// has gone far enough to mean one.
    fn band_box(&self, cx: &mut Context<Self>) -> AnyElement {
        let estiba = cx.entity();
        let tab = self.tab();
        let corners = self.band.as_ref().filter(|band| band.drawn).map(|band| {
            let (left, top, _, scrolled) = tab.list_frame();
            let from = point(px(left + band.from.0), px(top + scrolled + band.from.1));
            (from, point(px(band.to.0), px(band.to.1)))
        });
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                if let Some((from, to)) = corners {
                    let drawn = Bounds::from_corners(
                        point(from.x.min(to.x), from.y.min(to.y)),
                        point(from.x.max(to.x), from.y.max(to.y)),
                    )
                    .intersect(&bounds);
                    window.paint_quad(fill(drawn, c(SELECT).opacity(0.4)));
                    window.paint_quad(outline(drawn, c(SELECT_2), BorderStyle::Solid));
                }
                window.on_mouse_event({
                    let estiba = estiba.clone();
                    move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Bubble {
                            estiba.update(cx, |this, cx| {
                                if event.pressed_button == Some(MouseButton::Left) {
                                    this.drag_band(
                                        event.position.x.into(),
                                        event.position.y.into(),
                                    );
                                } else {
                                    this.end_band();
                                }
                                cx.notify();
                            });
                        }
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                        estiba.update(cx, |this, cx| {
                            this.end_band();
                            cx.notify();
                        });
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .into_any_element()
    }

    /// What an entry of a pane answers to, as a row or as a thumbnail: a
    /// click puts the cursor on it, a second one opens it, and the right
    /// button opens its menu.
    pub fn entry_target(
        left: bool,
        position: usize,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        div()
            .id((if left { "entry-left" } else { "entry-right" }, position))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                this.click_entry(left, position, event.modifiers(), event.click_count(), cx);
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.focus_pane(left);
                    this.set_cursor(position);
                    if !this.tab().selected.contains(&path) {
                        this.tab_mut().selected.clear();
                    }
                    this.open_menu(f32::from(event.position.x), f32::from(event.position.y));
                    cx.notify();
                }),
            )
    }

    /// The list of a pane. With one pane, `left` makes no difference.
    fn pane_list(&self, left: bool, cx: &mut Context<Self>) -> AnyElement {
        let (tab, _) = self.pane(left);
        if let Some(error) = &tab.error {
            return message(error.clone()).into_any_element();
        }
        if tab.view.is_empty() {
            return message(match &tab.sweep {
                _ if !tab.filter.is_empty() => {
                    tf!("Nothing here matches \u{201c}{}\u{201d}.", tab.filter)
                }
                Some(sweep) if sweep.running => t("Looking\u{2026}").to_string(),
                Some(sweep) => match &sweep.what {
                    What::Everything => t("There are no files below this folder.").to_string(),
                    What::Names(text) => {
                        tf!("No name below this folder has \u{201c}{}\u{201d}.", text)
                    }
                    What::Contents(text) => {
                        tf!(
                            "No file below this folder has \u{201c}{}\u{201d} in it.",
                            text
                        )
                    }
                },
                None => self.empty_message(tab),
            })
            .into_any_element();
        }
        if special::is_bin(&tab.dir) {
            return self.bin_list(left, cx);
        }
        if tab.layout == Layout::Grid {
            return self.pane_grid(left, cx);
        }
        let width = self.pane_width(left);
        let details = (tab.layout == Layout::Details)
            .then_some((width >= detail_date_from(), width >= detail_type_from()));
        let dated = details.is_some_and(|(date, _)| date);
        uniform_list(
            if left {
                "pane-list-left"
            } else {
                "pane-list-right"
            },
            tab.view.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let (tab, with_keys) = this.pane(left);
                let typing = this.input.is_some();
                let entries = tab.entries.clone();
                let renaming = this
                    .input
                    .as_ref()
                    .filter(|input| with_keys && input.kind == InputKind::Rename);
                let cut = this.clipboard.as_ref().filter(|clip| clip.cut);
                // What the name, the meter, the size and the columns leave
                // of the row, in characters of the smaller text.
                let taken = 190. * text_scale()
                    + match details {
                        Some((date, kind)) => {
                            (if date { detail_date_w() } else { 0. })
                                + (if kind { detail_type_w() } else { 0. })
                        }
                        None => 0.,
                    };
                range
                    .filter(|&position| position < tab.view.len())
                    .map(|position| {
                        let index = tab.view[position];
                        let entry = &entries[index];
                        let beside =
                            tab.sweep
                                .as_ref()
                                .map(|sweep| match sweep.lines.get(&entry.path) {
                                    Some(line) => Beside::Line(
                                        line.number,
                                        line.text.clone(),
                                        line.found.clone(),
                                    ),
                                    None => {
                                        let name = entry.name.chars().count() as f32 * 7.2;
                                        let room =
                                            unscaled(width - taken) - name.min(BESIDE_NAME_W);
                                        let room = room / 6.4;
                                        Beside::In(places::tail(
                                            &sweep::found_in(&tab.dir, entry),
                                            (room as usize).max(8),
                                        ))
                                    }
                                });
                        Self::entry_target(left, position, entry.path.clone(), cx).child(entry_row(
                            RowData {
                                beside,
                                git: this.git.state_of(&entry.path),
                                tags: this.tags.line(&entry.path),
                                entry,
                                size: tab.sizes[index],
                                total: tab.folder_total,
                                state: if position != tab.cursor {
                                    RowState::Rest
                                } else if with_keys && !typing {
                                    RowState::Cursor
                                } else {
                                    RowState::Trail
                                },
                                selected: tab.selected.contains(&entry.path),
                                marked: this.is_marked(&entry.path),
                                cut: cut.is_some_and(|clip| clip.paths.contains(&entry.path)),
                                detail: (this.sort == SortKey::Date && !dated)
                                    .then(|| files::format_date(entry.modified)),
                                details,
                                rename: renaming.filter(|_| position == tab.cursor),
                            },
                        ))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&tab.scroll)
        .size_full()
        .into_any_element()
    }

    /// A pane as thumbnails: as many to a line as fit across it.
    fn pane_grid(&self, left: bool, cx: &mut Context<Self>) -> AnyElement {
        let (tab, _) = self.pane(left);
        uniform_list(
            if left {
                "pane-grid-left"
            } else {
                "pane-grid-right"
            },
            tab.view.len().div_ceil(tab.across),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let (tab, _) = this.pane(left);
                let across = tab.across;
                let entries = tab.entries.clone();
                let last = (range.end * across).min(tab.view.len());
                let first = (range.start * across).min(last);
                let shown = tab.view[first..last].to_vec();
                let pictures: Vec<_> = shown
                    .iter()
                    .map(|&index| this.thumbnail(&entries[index], cx))
                    .collect();

                let (tab, with_keys) = this.pane(left);
                let typing = this.input.is_some();
                let renaming = this
                    .input
                    .as_ref()
                    .filter(|input| with_keys && input.kind == InputKind::Rename);
                let cut = this.clipboard.as_ref().filter(|clip| clip.cut);
                range
                    .map(|line| {
                        let tiles = (line * across..(line + 1) * across).map(|position| {
                            let Some(&index) = tab.view.get(position) else {
                                return div().flex_1().into_any_element();
                            };
                            let entry = &entries[index];
                            Self::entry_target(left, position, entry.path.clone(), cx)
                                .flex_1()
                                .min_w_0()
                                .child(entry_tile(TileData {
                                    entry,
                                    picture: pictures[position - first].clone(),
                                    state: if position != tab.cursor {
                                        RowState::Rest
                                    } else if with_keys && !typing {
                                        RowState::Cursor
                                    } else {
                                        RowState::Trail
                                    },
                                    selected: tab.selected.contains(&entry.path),
                                    marked: this.is_marked(&entry.path),
                                    git: this.git.state_of(&entry.path),
                                    tagged: !this.tags.store.of(&entry.path).is_empty(),
                                    cut: cut.is_some_and(|clip| clip.paths.contains(&entry.path)),
                                    rename: renaming.filter(|_| position == tab.cursor),
                                }))
                                .into_any_element()
                        });
                        div()
                            .w_full()
                            .h(px(grid_row_h()))
                            .px(px(GRID_PAD))
                            .flex()
                            .children(tiles)
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&tab.scroll)
        .size_full()
        .into_any_element()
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

        let mut facts: Vec<(&'static str, String)> = Vec::new();
        facts.push((t("Type"), files::kind(entry)));
        let in_bin = self.in_bin();
        facts.extend(self.bin_facts(&entry.path));
        facts.extend(self.photo_facts(&entry.path));
        facts.extend(self.document_facts(&entry.path));
        let media = self.media.as_ref().filter(|media| media.path == entry.path);
        if let Some(media) = media {
            let tags = &media.state.tags;
            if media.state.duration > 0. {
                facts.push((t("Length"), format_duration(media.state.duration)));
            }
            if let Some((width, height)) = tags.frame_size {
                facts.push((
                    t("Picture"),
                    with_codec(
                        &tags.video_codec,
                        if tags.frame_rate > 0. {
                            tf!(
                                "{} \u{d7} {}, {} frames a second",
                                width,
                                height,
                                (tags.frame_rate * 100.).round() / 100.
                            )
                        } else {
                            format!("{width} \u{d7} {height}")
                        },
                    ),
                ));
            }
            if tags.sample_rate > 0 {
                facts.push((
                    t("Sound"),
                    with_codec(
                        &tags.audio_codec,
                        format!(
                            "{} kHz, {}",
                            tags.sample_rate as f32 / 1000.,
                            match tags.channels {
                                1 => t("mono").to_string(),
                                2 => t("stereo").to_string(),
                                channels => tf!("{} channels", channels),
                            }
                        ),
                    ),
                ));
            }
            if tags.bit_rate > 0 {
                facts.push((t("Bit rate"), format!("{} kbps", tags.bit_rate / 1000)));
            }
            if entry.category == Category::Audio {
                if !tags.title.is_empty() {
                    facts.push((t("File"), entry.name.to_string()));
                }
                if tags.year > 0 {
                    facts.push((t("Year"), tags.year.to_string()));
                }
                if !tags.genre.is_empty() {
                    facts.push((t("Genre"), tags.genre.clone()));
                }
            }
        }
        let pdf = self.pdf.as_ref().filter(|pdf| pdf.path == entry.path);
        if let Some(pdf) = pdf.filter(|pdf| pdf.pages > 0) {
            facts.push((t("Pages"), files::format_count(pdf.pages as u64)));
            facts.push((
                t("Paper"),
                format!("{} \u{d7} {} mm", pdf.paper.0.round(), pdf.paper.1.round()),
            ));
        }
        if let Some(size) = size {
            facts.push((
                t("Size"),
                format!(
                    "{} ({} bytes)",
                    format_size(size),
                    files::format_count(size)
                ),
            ));
        }
        facts.extend(self.archive_facts(&entry.path));
        if let Some((scan, node)) = &scanned
            && entry.is_dir
        {
            facts.push((
                t("In total"),
                files::plural(scan.node(*node).files, "file", "files"),
            ));
        }
        if entry.modified.is_some() && !in_bin {
            facts.push((t("Modified"), format_time(entry.modified)));
        }
        let inside = sweep::found_in(&self.tab().dir, entry);
        if self.tab().sweep.is_some() && !inside.is_empty() {
            facts.push((t("Folder"), places::tail(&inside, 40)));
        }
        if let Some(state) = self.git.state_of(&entry.path) {
            facts.push((t("Git"), state.words().to_string()));
        }
        if let Some(tags) = self.tags.line(&entry.path) {
            facts.push((t("Tags"), tags));
        }
        let pick = |label: &str| {
            facts
                .iter()
                .find(|(name, _)| *name == label)
                .map(|(_, value)| value.clone())
        };
        // The line under the name says what the file is in a few words. It
        // starts with its kind, or with the language of a text.
        let said = [
            size.map(format_size),
            pick(t("Dimensions")),
            pick(t("Length")),
            entry.modified.map(|_| {
                if in_bin {
                    tf!("deleted {}", format_time(entry.modified))
                } else {
                    tf!("modified {}", format_time(entry.modified))
                }
            }),
            self.git
                .state_of(&entry.path)
                .map(|state| tf!("git: {}", state.words().to_lowercase())),
            self.tags
                .line(&entry.path)
                .map(|tags| tf!("tags: {}", tags)),
        ];
        let summary = |first: String| {
            std::iter::once(first)
                .chain(said.iter().flatten().cloned())
                .collect::<Vec<_>>()
                .join(", ")
        };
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
                            .w(scaled(104.))
                            .flex_none()
                            .text_color(c(TEXT_3))
                            .child(label),
                    )
                    .child(if label == t("Deleted from") {
                        tail(value).flex_1()
                    } else {
                        clipped(value).flex_1()
                    })
            }));
        let sums = self.render_checksums(entry, cx);

        // A file with something to show keeps what is known of it away until
        // it is asked for, so that what it shows has the room.
        let shows = matches!(
            tab.preview,
            Preview::Image
                | Preview::Media
                | Preview::Pdf
                | Preview::Text { .. }
                | Preview::Document
                | Preview::Hex
        );
        let tool =
            |id: &'static str, glyph: &'static str, on: bool, says: &'static str, command: &str| {
                tool_button(id, glyph, on).tooltip(tip(says, self.first_key(command)))
            };
        let mut tools: Vec<AnyElement> = Vec::new();
        if !entry.is_dir && !entry.cloud && !tab.packed && page_and_source(&entry.name) {
            tools.push(
                tool(
                    "preview-source",
                    "icons/code.svg",
                    self.as_source,
                    t("The text it is written as"),
                    "browse.source",
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.toggle_source();
                    cx.notify();
                }))
                .into_any_element(),
            );
        }
        if matches!(tab.preview, Preview::Text { .. }) {
            tools.push(
                tool(
                    "preview-wrap",
                    "icons/wrap-text.svg",
                    self.wrap_text,
                    t("Wrap long lines"),
                    "browse.wrap",
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.toggle_wrap(cx);
                    cx.notify();
                }))
                .into_any_element(),
            );
        }
        if shows {
            tools.push(
                tool(
                    "preview-details",
                    "icons/info.svg",
                    self.preview_facts,
                    t("Details"),
                    "browse.details",
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.toggle_preview_facts(cx);
                    cx.notify();
                }))
                .into_any_element(),
            );
        }
        tools.extend(self.checksum_button(cx).map(IntoElement::into_any_element));
        // A narrow preview leaves these two to the menu and to their keys.
        if unscaled(self.preview_width()) >= 380. && !in_bin && !tab.packed {
            if !entry.is_dir {
                let path = entry.path.clone();
                tools.push(
                    tool_button("preview-open-file", "icons/external-link.svg", false)
                        .tooltip(tip(t("Open"), None))
                        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                            cx.open_with_system(&path);
                        }))
                        .into_any_element(),
                );
            }
            let path = entry.path.clone();
            tools.push(
                tool_button("preview-show-file", "icons/folder-open.svg", false)
                    .tooltip(tip(t("Show in Explorer"), None))
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        cx.reveal_path(&path);
                    }))
                    .into_any_element(),
            );
        }
        tools.push(
            tool(
                "preview-whole",
                if self.wide {
                    "icons/minimize-2.svg"
                } else {
                    "icons/maximize-2.svg"
                },
                self.wide,
                t("Fill the window"),
                "browse.whole-window",
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.fill_window();
                cx.notify();
            }))
            .into_any_element(),
        );
        let head = div()
            .flex()
            .flex_none()
            .items_start()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(scaled(15.))
                    .line_height(scaled(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_clamp(2)
                    .child(entry.name.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(2.))
                    .my(px(-2.))
                    .children(tools),
            );

        let path = entry.path.clone();
        let open_button = button("preview-open", t("Open"), ButtonKind::Plain, false).on_click(
            cx.listener(move |_, _: &ClickEvent, _, cx| {
                cx.open_with_system(&path);
            }),
        );
        let folder_path = entry.path.clone();
        let reveal_button = button(
            "preview-reveal",
            t("Show in Explorer"),
            ButtonKind::Plain,
            false,
        )
        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
            cx.reveal_path(&folder_path);
        }));
        // What is in the Recycle Bin goes back or goes for good.
        let actions = if in_bin {
            let act = |action: Action| {
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.run_action(action, cx);
                    cx.notify();
                })
            };
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .child(
                    button("preview-restore", t("Restore"), ButtonKind::Primary, false)
                        .on_click(act(Action::Restore)),
                )
                .child(
                    button(
                        "preview-purge",
                        t("Delete permanently"),
                        ButtonKind::DangerOutline,
                        false,
                    )
                    .on_click(act(Action::DeleteForever)),
                )
        } else if tab.packed {
            // Nothing in an archive is a file another program can be handed.
            div().flex().child(
                button("preview-extract", t("Extract"), ButtonKind::Plain, false).on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.run_action(Action::Extract, cx);
                        cx.notify();
                    }),
                ),
            )
        } else {
            // In a narrow pane the buttons take a second line.
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .child(open_button)
                .child(reveal_button)
        };

        let frame = div()
            .size_full()
            .px(px(16.))
            .pt(px(12.))
            .pb(px(12.))
            .flex()
            .flex_col()
            .gap(px(12.));
        let mut around = Around {
            frame,
            head,
            summary: summary(files::kind(entry)),
            facts: fact_list.into_any_element(),
            show_facts: !shows || self.preview_facts,
            sums,
            actions: actions.into_any_element(),
            keep_actions: in_bin || tab.packed,
        };

        match &tab.preview {
            Preview::Empty => div().into_any_element(),
            Preview::Image => {
                if let Some(reason) = self.picture_failed(&entry.path) {
                    return around.nothing(entry, reason.into());
                }
                around.show(
                    None,
                    div()
                        .id("preview-picture")
                        .flex_1()
                        .min_h(px(120.))
                        .rounded(px(4.))
                        .bg(c(CHROME))
                        .relative()
                        .overflow_hidden()
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.open_viewer();
                            cx.notify();
                        }))
                        .child(self.preview_picture(entry)),
                )
            }
            Preview::Media => {
                let Some(media) = media else {
                    return around.frame.into_any_element();
                };
                if let Some(reason) = media.state.failed {
                    return around.nothing(entry, reason.into());
                }
                let state = &media.state;
                let ready = state.loaded;
                let played = if state.duration > 0. {
                    (state.position / state.duration) as f32
                } else {
                    0.
                };
                let round = |id: &'static str, glyph: &'static str| {
                    div()
                        .id(id)
                        .size(scaled(28.))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .when(ready, |button| {
                            button.cursor_pointer().hover(|style| style.bg(c(HOVER)))
                        })
                        .child(icon(glyph, 16., if ready { TEXT_2 } else { TEXT_3 }))
                };
                let play = div()
                    .id("media-play")
                    .size(scaled(if entry.category == Category::Video {
                        32.
                    } else {
                        40.
                    }))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(c(BONE))
                    .map(|button| {
                        if ready {
                            button
                                .cursor_pointer()
                                .hover(|style| style.bg(c(BONE_HOVER)))
                        } else {
                            button.opacity(0.45)
                        }
                    })
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.toggle_playing();
                        cx.notify();
                    }))
                    .child(icon(
                        if state.playing {
                            "icons/pause.svg"
                        } else {
                            "icons/play.svg"
                        },
                        16.,
                        ON_BONE,
                    ));
                let clock = |text: String| {
                    div()
                        .flex_none()
                        .font_family(MONO_FONT)
                        .text_size(scaled(12.))
                        .text_color(c(TEXT_2))
                        .child(text)
                };
                let volume = div()
                    .ml_auto()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .id("media-mute")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.toggle_mute(cx);
                                cx.notify();
                            }))
                            .child(icon(
                                if self.volume > 0. {
                                    "icons/volume-2.svg"
                                } else {
                                    "icons/volume-x.svg"
                                },
                                16.,
                                TEXT_2,
                            )),
                    )
                    .child(div().w(px(64.)).flex_none().child(self.slider(
                        Slider::Volume,
                        self.volume as f32,
                        Track::Line,
                        cx,
                    )));

                if entry.category == Category::Video {
                    around.show(
                        None,
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .child(
                                div()
                                    .id("media-picture")
                                    .flex_1()
                                    .min_h(px(120.))
                                    .rounded(px(4.))
                                    .bg(c(CHROME))
                                    .relative()
                                    .overflow_hidden()
                                    .when(ready, |picture| picture.cursor_pointer())
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.toggle_playing();
                                        cx.notify();
                                    }))
                                    .when_some(media.picture.clone(), |area, picture| {
                                        area.child(whole(img(picture)))
                                    })
                                    .when(media.picture.is_none(), |area| {
                                        area.flex()
                                            .items_center()
                                            .justify_center()
                                            .text_color(c(TEXT_3))
                                            .child(t("Loading…"))
                                    }),
                            )
                            .children(state.silent.map(|why| {
                                div()
                                    .flex_none()
                                    .text_size(scaled(12.))
                                    .line_height(scaled(16.))
                                    .text_color(c(TEXT_3))
                                    .child(why)
                            }))
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(10.))
                                    .child(play)
                                    .child(clock(format_duration(state.position)))
                                    .child(div().flex_1().min_w(px(40.)).child(self.slider(
                                        Slider::Position,
                                        played,
                                        Track::Line,
                                        cx,
                                    )))
                                    .child(clock(format_duration(state.duration)))
                                    .child(volume),
                            ),
                    )
                } else {
                    // The cover and the names in the middle of the room,
                    // with the sound under them and the keys under that.
                    around.show(
                        None,
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .gap(px(14.))
                            .child(audio_heading(entry, media))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_none()
                                    .gap(px(6.))
                                    .child(self.slider(
                                        Slider::Position,
                                        played,
                                        Track::Wave {
                                            peaks: state.waveform.clone(),
                                            filled: state.waveform_filled,
                                        },
                                        cx,
                                    ))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .child(clock(format!(
                                                "{} / {}",
                                                format_duration(state.position),
                                                format_duration(state.duration)
                                            )))
                                            .child(volume),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(10.))
                                    .child(round("media-back", "icons/skip-back.svg").on_click(
                                        cx.listener(|this, _: &ClickEvent, _, cx| {
                                            this.seek_by(-10.);
                                            cx.notify();
                                        }),
                                    ))
                                    .child(play)
                                    .child(
                                        round("media-forward", "icons/skip-forward.svg").on_click(
                                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                                this.seek_by(10.);
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            ),
                    )
                }
            }
            Preview::Pdf => {
                let Some(pdf) = pdf else {
                    return around.frame.into_any_element();
                };
                if let Some(reason) = pdf.failed {
                    return around.nothing(entry, reason.into());
                }
                let top = (pdf.pages > 1).then(|| tf!("Page {} of {}", pdf.page + 1, pdf.pages));
                around.show(top, self.render_pdf_pages(pdf, cx))
            }
            Preview::Text {
                lines,
                numbers,
                spans,
                language,
                truncated,
                scroll,
                longest,
                more,
            } => {
                let lines = lines.clone();
                let numbers = numbers.clone();
                let spans = spans.clone();
                let count = lines.len();
                let counted = last_line(&numbers) as usize;
                // Room for the longest number, and for four digits at least.
                let gutter = 14. + 7.5 * counted.to_string().len().max(4) as f32;
                // A list keeps where it was scrolled to by its name, so
                // each file has its own.
                let own = {
                    use std::hash::{Hash, Hasher};
                    let mut hasher = std::collections::hash_map::DefaultHasher::new();
                    entry.path.hash(&mut hasher);
                    hasher.finish() as usize
                };
                // The lines after these are read when the view comes near
                // the last of them: within 400 lines, or within half of what
                // there is where a few very long lines are all of it.
                let goes_on = more.is_some();
                let ahead = TEXT_AHEAD.min(count / 2) + 1;
                if let Some(language) = language {
                    around.summary = summary(language.to_string());
                }
                let wrap = self.wrap_text;
                let line = move |index: usize| {
                    div()
                        .flex()
                        .items_start()
                        .child(
                            div()
                                .w(scaled(gutter))
                                .pr(px(10.))
                                .flex_none()
                                .flex()
                                .justify_end()
                                .text_color(c(GUTTER_TEXT))
                                // A row that goes on from the one before
                                // has no number.
                                .when(numbers[index] != 0, |gutter| {
                                    gutter.child(numbers[index].to_string())
                                }),
                        )
                        .child(
                            div()
                                .pr(px(10.))
                                .map(|text| {
                                    if wrap {
                                        text.flex_1().min_w_0()
                                    } else {
                                        text.flex_none().whitespace_nowrap()
                                    }
                                })
                                .child(code_line(lines[index].clone(), spans.get(index))),
                        )
                };
                // Wrapped, a line is as tall as it needs. Unwrapped, every
                // line is one row and the list goes sideways as far as the
                // longest.
                let text = if wrap {
                    list(
                        scroll.clone(),
                        cx.processor(move |this, index: usize, _, cx| {
                            if goes_on && index + ahead >= count {
                                this.more_text(cx);
                            }
                            line(index).w_full().into_any_element()
                        }),
                    )
                    .size_full()
                    .into_any_element()
                } else {
                    uniform_list(
                        ("text-preview", own),
                        count,
                        cx.processor(move |this, range: Range<usize>, _, cx| {
                            if goes_on && range.end + ahead > count {
                                this.more_text(cx);
                            }
                            range
                                .map(|index| crate::ui::list_item(line(index).h(scaled(18.))))
                                .collect::<Vec<_>>()
                        }),
                    )
                    .with_width_from_item(Some(*longest))
                    .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                    .size_full()
                    .into_any_element()
                };
                around.show(
                    Some(if *truncated || goes_on {
                        tn!(counted, "First {} line", "First {} lines")
                    } else {
                        files::plural(counted as u64, "line", "lines")
                    }),
                    div()
                        .flex_1()
                        .min_h_0()
                        .py(px(8.))
                        .rounded(px(4.))
                        .bg(c(CHROME))
                        .overflow_hidden()
                        .font_family(MONO_FONT)
                        .text_size(scaled(12.))
                        .line_height(scaled(18.))
                        .child(text),
                )
            }
            Preview::Document if self.previews.slides().is_some() => {
                self.render_slides(around, entry, cx)
            }
            Preview::Document if self.previews.sheets().is_some() => {
                self.render_sheets(around, entry, cx)
            }
            Preview::Document if self.previews.paper() => self.render_paper(around, entry, cx),
            Preview::Document => self.render_document(around, entry, cx),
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
                let repo = self.git.repo_of(&entry.path);
                let said: Vec<Option<git::State>> = children
                    .iter()
                    .map(|(child, _)| repo?.state_of(&child.path))
                    .collect();
                let total: u64 = children.iter().filter_map(|(_, size)| *size).sum();
                let listed = children.len();

                let folder = entry.path.clone();
                around
                    .frame
                    .child(around.head)
                    .when_some(big_size, |frame, size| {
                        frame.child(
                            div()
                                .text_size(scaled(28.))
                                .line_height(scaled(31.))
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
                                            .w(scaled(104.))
                                            .flex_none()
                                            .text_color(c(TEXT_3))
                                            .child(t("Contains")),
                                    )
                                    .child(clipped(contains)),
                            )
                            .child(around.facts),
                    )
                    .when_some(split, |frame, (by_category, size)| {
                        frame.child(category_split(&by_category, size))
                    })
                    .child(match error {
                        Some(error) => message(error.clone()).into_any_element(),
                        None if listed == 0 => {
                            message(t("This folder is empty.")).into_any_element()
                        }
                        None => div()
                            .flex_1()
                            .min_h_0()
                            .mx(px(-8.))
                            .child(
                                uniform_list(
                                    "folder-preview",
                                    listed,
                                    cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                                        range
                                            .map(|index| {
                                                let (entry, size) = &children[index];
                                                let (folder, inside) =
                                                    (folder.clone(), entry.path.clone());
                                                // A press goes into the folder,
                                                // with the cursor on this one.
                                                crate::ui::list_item(
                                                    div()
                                                        .id(("folder-preview-row", index))
                                                        .on_click(cx.listener(
                                                            move |this, _: &ClickEvent, _, cx| {
                                                                this.navigate(
                                                                    folder.clone(),
                                                                    Some(inside.clone()),
                                                                );
                                                                cx.notify();
                                                            },
                                                        ))
                                                        .child(entry_row(RowData {
                                                            git: said[index],
                                                            ..RowData::plain(
                                                                entry,
                                                                *size,
                                                                total,
                                                                RowState::Rest,
                                                            )
                                                        })),
                                                )
                                            })
                                            .collect::<Vec<_>>()
                                    }),
                                )
                                .size_full(),
                            )
                            .into_any_element(),
                    })
                    .into_any_element()
            }
            Preview::Archive => {
                let packed = self.previews.packed.as_ref();
                match packed
                    .filter(|packed| packed.path == entry.path)
                    .map(|packed| &packed.state)
                {
                    Some(PackedState::Listed(top)) if top.entries.is_empty() => {
                        around.list(message(t("This archive is empty.")))
                    }
                    Some(PackedState::Listed(top)) => {
                        let top = top.clone();
                        let total: u64 = top.entries.iter().map(|inside| inside.size).sum();
                        let archive = entry.path.clone();
                        around.list(
                            div().flex_1().min_h_0().mx(px(-8.)).child(
                                uniform_list(
                                    "archive-preview",
                                    top.entries.len(),
                                    cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                                        range
                                            .map(|index| {
                                                let inside = &top.entries[index];
                                                let (archive, path) =
                                                    (archive.clone(), inside.path.clone());
                                                crate::ui::list_item(
                                                    div()
                                                        .id(("archive-preview-row", index))
                                                        .on_click(cx.listener(
                                                            move |this, _: &ClickEvent, _, cx| {
                                                                this.navigate(
                                                                    archive.clone(),
                                                                    Some(path.clone()),
                                                                );
                                                                cx.notify();
                                                            },
                                                        ))
                                                        .child(entry_row(RowData::plain(
                                                            inside,
                                                            Some(inside.size),
                                                            total,
                                                            RowState::Rest,
                                                        ))),
                                                )
                                            })
                                            .collect::<Vec<_>>()
                                    }),
                                )
                                .size_full(),
                            ),
                        )
                    }
                    Some(PackedState::Failed(why)) => around.nothing(entry, why.to_string()),
                    _ => around.list(div()),
                }
            }
            Preview::Hex => match &self.previews.hex {
                Some(hex) if hex.path == entry.path => match hex.failed {
                    Some(reason) => around.nothing(entry, reason.into()),
                    None => self.render_hex(around, hex, cx),
                },
                _ => around.frame.into_any_element(),
            },
            Preview::Other => around.nothing(
                entry,
                match self.place_note() {
                    Some(note) => note,
                    None if entry.cloud => {
                        t("In the cloud, not on this disk. Opening it downloads it.")
                    }
                    None => t("This file is empty."),
                }
                .into(),
            ),
        }
    }

    /// A track the pointer presses or drags along: the position in a file, or
    /// the volume. It keeps following the pointer outside its own bounds.
    fn slider(
        &self,
        slider: Slider,
        fraction: f32,
        track: Track,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let estiba = cx.entity();
        let height = match track {
            Track::Line => 16.,
            Track::Wave { .. } => WAVE_H,
        };
        // The thumb of a line stops with its edge at the end of the track.
        let inset = match track {
            Track::Line => px(THUMB / 2.),
            Track::Wave { .. } => px(0.),
        };
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                match &track {
                    Track::Line => paint_line(bounds, fraction, window),
                    Track::Wave { peaks, filled } => {
                        paint_wave(bounds, peaks, *filled, fraction, window);
                    }
                }
                window.set_cursor_style(CursorStyle::PointingHand, &hitbox);
                let along = move |x: Pixels| {
                    let length = bounds.size.width - inset * 2.;
                    if length <= px(0.) {
                        return 0.;
                    }
                    ((x - bounds.left() - inset) / length).clamp(0., 1.)
                };
                window.on_mouse_event({
                    let estiba = estiba.clone();
                    move |event: &MouseDownEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble
                            && event.button == MouseButton::Left
                            && hitbox.is_hovered(window)
                        {
                            estiba.update(cx, |this, cx| {
                                this.slide(slider, along(event.position.x), cx);
                                cx.notify();
                            });
                        }
                    }
                });
                window.on_mouse_event({
                    let estiba = estiba.clone();
                    move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Bubble
                            && event.pressed_button == Some(MouseButton::Left)
                        {
                            estiba.update(cx, |this, cx| {
                                if this.sliding() == Some(slider) {
                                    this.slide(slider, along(event.position.x), cx);
                                    cx.notify();
                                }
                            });
                        }
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                        estiba.update(cx, |this, cx| {
                            if this.sliding() == Some(slider) {
                                this.end_slide(cx);
                                cx.notify();
                            }
                        });
                    }
                });
            },
        )
        .w_full()
        .h(px(height))
        .flex_none()
        .into_any_element()
    }

    fn sliding(&self) -> Option<Slider> {
        self.media.as_ref().and_then(|media| media.sliding)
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

const WAVE_H: f32 = 72.;
const THUMB: f32 = 12.;

enum Track {
    /// A thin line with a thumb.
    Line,
    /// The loudness of an audio file over time. `filled` of the peaks are
    /// known so far.
    Wave { peaks: Arc<Vec<f32>>, filled: usize },
}

fn paint_line(bounds: Bounds<Pixels>, fraction: f32, window: &mut Window) {
    let fraction = fraction.clamp(0., 1.);
    let middle = bounds.top() + bounds.size.height / 2.;
    let travel = bounds.size.width - px(THUMB);
    let thumb = bounds.left() + px(THUMB / 2.) + travel * fraction;
    let line = |from: Pixels, to: Pixels| {
        Bounds::new(point(from, middle - px(2.)), size(to - from, px(4.)))
    };
    window
        .paint_quad(fill(line(bounds.left(), bounds.right()), c(METER_TRACK)).corner_radii(px(2.)));
    window.paint_quad(fill(line(bounds.left(), thumb), c(BONE)).corner_radii(px(2.)));
    let disc = |radius: f32| {
        Bounds::new(
            point(thumb - px(radius), middle - px(radius)),
            size(px(radius * 2.), px(radius * 2.)),
        )
    };
    window.paint_quad(fill(disc(THUMB / 2. + 3.), c(HOLD)).corner_radii(px(THUMB / 2. + 3.)));
    window.paint_quad(fill(disc(THUMB / 2.), c(BONE)).corner_radii(px(THUMB / 2.)));
}

fn paint_wave(
    bounds: Bounds<Pixels>,
    peaks: &[f32],
    filled: usize,
    fraction: f32,
    window: &mut Window,
) {
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    let bars = (width / 2.) as usize;
    if bars == 0 {
        return;
    }
    // Quiet recordings fill the height too: bars are relative to the loudest.
    let loudest = peaks.iter().copied().fold(0.02f32, f32::max);
    let known = filled.min(peaks.len());
    for bar in 0..bars {
        let from = bar * peaks.len() / bars;
        let to = ((bar + 1) * peaks.len() / bars).max(from + 1);
        let tall = if from < known {
            let peak = peaks[from..to.min(known)]
                .iter()
                .copied()
                .fold(0f32, f32::max);
            (peak / loudest * height).clamp(2., height)
        } else {
            2.
        };
        let colour = if (bar as f32) < fraction * bars as f32 {
            BONE
        } else {
            WAVE_REST
        };
        window.paint_quad(fill(
            Bounds::new(
                point(
                    bounds.left() + px(bar as f32 * 2.),
                    bounds.top() + px((height - tall) / 2.),
                ),
                size(px(1.), px(tall)),
            ),
            c(colour),
        ));
    }
}

/// The cover, if the file has one, next to what its tags call it.
fn audio_heading(entry: &Entry, media: &Media) -> gpui::Div {
    let tags = &media.state.tags;
    let line =
        |text: &str, colour: u32| clipped(text.to_string()).max_w_full().text_color(c(colour));
    div()
        .flex()
        .flex_col()
        .flex_none()
        .items_center()
        .gap(px(12.))
        .child(match &media.picture {
            Some(cover) => img(cover.clone())
                .size(px(144.))
                .flex_none()
                .rounded(px(6.))
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
            None => div()
                .size(px(72.))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .border_1()
                .border_color(c(LINE_2))
                .child(icon(entry.category.icon(), 28., entry.category.color()))
                .into_any_element(),
        })
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(2.))
                .when(!tags.title.is_empty(), |column| {
                    column.child(
                        line(&tags.title, TEXT)
                            .text_size(scaled(16.))
                            .line_height(scaled(22.))
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                })
                .when(!tags.artist.is_empty(), |column| {
                    column.child(line(&tags.artist, TEXT_2))
                })
                .when(!tags.album.is_empty(), |column| {
                    column.child(line(&tags.album, TEXT_3))
                }),
        )
}

/// A picture shown whole inside the area around it. It lies over the area
/// and not in its flow, where a tall picture would push the area taller
/// than the column and lose its lower part.
pub(crate) fn whole(picture: gpui::Img) -> gpui::Img {
    picture
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .object_fit(ObjectFit::Contain)
}

/// A line of code with its tokens in their colours.
fn code_line(line: SharedString, spans: Option<&Vec<syntax::Span>>) -> StyledText {
    let colours = spans.into_iter().flatten().map(|(range, kind)| {
        let colour = match kind {
            syntax::Kind::Keyword => CODE_KEYWORD,
            syntax::Kind::Type => CODE_TYPE,
            syntax::Kind::Str => CODE_STRING,
            syntax::Kind::Comment => CODE_COMMENT,
            syntax::Kind::Number => CODE_NUMBER,
            syntax::Kind::Function => CODE_FUNCTION,
            syntax::Kind::Macro => CODE_MACRO,
        };
        (range.clone(), HighlightStyle::color(c(colour)))
    });
    StyledText::new(line).with_highlights(colours)
}

/// A line about the picture or the sound, with the name of its codec in
/// front when Windows gives one.
fn with_codec(codec: &str, rest: String) -> String {
    if codec.is_empty() {
        rest
    } else {
        format!("{codec}, {rest}")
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
        .text_size(scaled(12.))
        .line_height(scaled(16.))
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

/// How many names the dialog that renames several shows.
const NAMES_SHOWN: usize = 8;

impl Estiba {
    /// The dialog that renames everything selected: what to find and what to
    /// write, and the names that come of it before any is given.
    pub fn render_bulk_rename(&self, cx: &mut Context<Self>) -> AnyElement {
        let (Some(bulk), Some(input)) = (&self.bulk, &self.input) else {
            return div().into_any_element();
        };
        let count = bulk.old.len();
        let changing = bulk.changing();
        let blocked = bulk.blocked();
        let ready = blocked == 0 && changing > 0;

        let field = |index: usize, id: &'static str, label: &'static str, empty: &'static str| {
            let text = if index == 0 { &bulk.find } else { &bulk.with };
            let active = bulk.field == index;
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(
                    div()
                        .w(scaled(96.))
                        .flex_none()
                        .text_color(c(TEXT_2))
                        .child(label),
                )
                .child(
                    div()
                        .id(id)
                        .flex_1()
                        .min_w_0()
                        .h(scaled(30.))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .rounded(px(4.))
                        .bg(c(HOLD))
                        .border_1()
                        .border_color(c(if active { BONE } else { LINE }))
                        .font_family(MONO_FONT)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.bulk_field(index);
                            cx.notify();
                        }))
                        .child(if active {
                            editing(&input.text, input.caret, input.selection()).into_any_element()
                        } else if text.is_empty() {
                            clipped(empty).text_color(c(TEXT_3)).into_any_element()
                        } else {
                            clipped(text.clone()).into_any_element()
                        }),
                )
        };

        // The names that cannot be given come first, so that none hides
        // below the ones on show.
        let mut order: Vec<usize> = (0..count).collect();
        order.sort_by_key(|&index| bulk.problems[index].is_none());
        let names = order.iter().take(NAMES_SHOWN).map(|&index| {
            let new_color = if bulk.problems[index].is_some() {
                DANGER
            } else if bulk.changes(index) {
                TEXT
            } else {
                TEXT_3
            };
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .font_family(MONO_FONT)
                .text_size(scaled(12.))
                .line_height(scaled(18.))
                .child(
                    clipped(bulk.old[index].0.clone())
                        .flex_1()
                        .text_color(c(TEXT_2)),
                )
                .child(icon("icons/arrow-right.svg", 12., TEXT_3).flex_none())
                .child(
                    clipped(bulk.new[index].clone())
                        .flex_1()
                        .text_color(c(new_color)),
                )
        });
        let summary = match bulk.problems.iter().flatten().next() {
            Some(problem) => tn!(
                blocked as u64,
                "{} name cannot be given. {}",
                "{} names cannot be given. {}",
                problem
            ),
            None if changing == 0 => t("No name changes yet.").to_string(),
            None if changing == count => t("Every name changes.").to_string(),
            None => tf!("{} of {} names change.", changing, count),
        };

        div()
            .id("bulk-scrim")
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
                    this.close_bulk();
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("bulk")
                    .occlude()
                    .w(scaled(560.))
                    .p(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .rounded(px(6.))
                    .bg(c(DECK))
                    .border_1()
                    .border_color(c(LINE_2))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .text_size(scaled(17.))
                            .line_height(scaled(22.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tf!("Rename {} items", count)),
                    )
                    .child(field(0, "bulk-find", t("Find"), t("Nothing: write the whole name below")))
                    .child(field(
                        1,
                        "bulk-with",
                        if bulk.find.is_empty() {
                            t("New name")
                        } else {
                            t("Replace with")
                        },
                        "",
                    ))
                    .child(
                        div()
                            .text_size(scaled(12.))
                            .line_height(scaled(16.))
                            .text_color(c(TEXT_3))
                            .child(t("* is the name it has now. # is its place in the list, and ## counts 01, 02, 03.")),
                    )
                    .child(
                        div()
                            .p(px(10.))
                            .flex()
                            .flex_col()
                            .rounded(px(4.))
                            .bg(c(CHROME))
                            .children(names)
                            .when(count > NAMES_SHOWN, |list| {
                                list.child(
                                    div()
                                        .text_size(scaled(12.))
                                        .line_height(scaled(18.))
                                        .text_color(c(TEXT_3))
                                        .child(tf!("and {} more", count - NAMES_SHOWN)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .pt(px(4.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                clipped(summary)
                                    .flex_1()
                                    .text_size(scaled(12.))
                                    .text_color(c(if blocked > 0 { DANGER } else { TEXT_2 })),
                            )
                            .child(
                                button("bulk-cancel", t("Cancel"), ButtonKind::Plain, false).on_click(
                                    cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.close_bulk();
                                        cx.notify();
                                    }),
                                ),
                            )
                            .child(
                                button("bulk-rename", t("Rename"), ButtonKind::Primary, false)
                                    .when(!ready, |button| button.opacity(0.45))
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.commit_bulk(cx);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}
