//! The window frame: title bar with tabs, toolbar, rail, status bar and the
//! permanent-delete dialog.

use std::sync::{Arc, atomic::Ordering};

use gpui::{
    AnyElement, ClickEvent, Context, FontFeatures, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Render, StatefulInteractiveElement, Styled, Window,
    WindowControlArea, canvas, div, prelude::FluentBuilder, px,
};

use crate::{
    app::{Action, Estiba, InputKind, Mode, UpdateAction, UpdateState},
    commands,
    files::{self, Layout, format_size},
    jump::RECENT_IN_RAIL,
    lang::{en, t, tf},
    places,
    preview::{Sum, SumState},
    settings::OnSpace,
    special,
    tags::Showing,
    theme::*,
    ui::{ButtonKind, button, clipped, editing, hint, icon, icon_button, meter},
    update::{self, Track},
};

impl Render for Estiba {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.pump_media(window, cx);
        let width = f32::from(window.viewport_size().width);
        let narrow = narrow(width);
        let short = unscaled(f32::from(window.viewport_size().height)) < 720.;
        self.sync_disk(cx);
        self.sync_cleanup(cx);
        self.sync_pdf(cx);
        self.sync_previews(cx);
        self.fit_panes(width);
        self.sync_watches(cx);
        self.sync_sizes(cx);
        self.sync_far(cx);
        self.sync_git(cx);
        self.sync_tags(cx);
        self.sync_session(cx);
        self.sync_visits(cx);
        self.sync_find(cx);
        self.sync_clipboard();
        self.sync_special(cx);
        self.sync_viewer(window, cx);
        // A picture that fills the window takes the place of the toolbar,
        // the rail and the view.
        let (toolbar, middle) = if self.viewer.is_some() {
            (None, self.render_viewer(cx))
        } else {
            let body: AnyElement = match self.mode {
                Mode::Browse => self.render_browse(cx).into_any_element(),
                Mode::Disk => self.render_disk(width, short, cx).into_any_element(),
                Mode::Deletion => self.render_deletion(cx).into_any_element(),
            };
            let middle = div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(self.render_rail(narrow, cx))
                .child(div().flex_1().min_w_0().h_full().flex().child(body));
            (
                Some(self.render_toolbar(width, narrow, cx).into_any_element()),
                middle.into_any_element(),
            )
        };

        div()
            .id("estiba")
            .size_full()
            .flex()
            .flex_col()
            .bg(c(HOLD))
            .text_color(c(TEXT))
            .font_family(UI_FONT)
            .font_features(FontFeatures(Arc::new(vec![("tnum".into(), 1)])))
            .text_size(scaled(13.))
            .line_height(scaled(18.))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .child(self.render_title_bar(window, cx))
            .children(toolbar)
            .child(middle)
            .child(self.render_status(narrow, cx))
            .child(self.watch_page())
            .when(self.updates.panel.is_some(), |root| {
                root.child(self.render_about(cx))
            })
            .when(self.settings_dialog.is_some(), |root| {
                root.child(self.render_settings(window, cx))
            })
            .when(self.menu.is_some(), |root| {
                root.child(self.render_menu(window, cx))
            })
            .when(self.queue_panel.is_some(), |root| {
                root.child(self.render_queue(cx))
            })
            .when(self.places.list.is_some(), |root| {
                root.child(self.render_places(window, cx))
            })
            .when(self.tags.list.is_some(), |root| {
                root.child(self.render_tags(window, cx))
            })
            .when(self.compare.is_some(), |root| {
                root.child(self.render_compare(window, cx))
            })
            .when(self.find.is_some(), |root| {
                root.child(self.render_find(window, cx))
            })
            .when(self.palette.is_some(), |root| {
                root.child(self.render_palette(window, cx))
            })
            .when(self.confirm.is_some(), |root| {
                root.child(self.render_confirm(cx))
            })
            .when(self.clash.is_some(), |root| {
                root.child(self.render_clash(cx))
            })
            .when(self.bulk.is_some(), |root| {
                root.child(self.render_bulk_rename(cx))
            })
    }
}

impl Estiba {
    /// The hints of the status bar are chosen before the page of a preview
    /// is measured, so they learn a frame late whether it scrolls. This
    /// comes after the page and asks for that frame.
    fn watch_page(&self) -> impl IntoElement {
        let seen = self.previews.page_scrolls();
        let page = self
            .previews
            .document
            .as_ref()
            .filter(|_| self.previews.has_page())
            .map(|document| document.scroll.clone());
        canvas(
            move |_, window, _| {
                let scrolls = page
                    .as_ref()
                    .is_some_and(|page| page.max_offset_for_scrollbar().y > px(0.));
                if scrolls != seen {
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_0()
    }

    fn render_title_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = self.tabs.iter().enumerate().map(|(index, tab)| {
            let active = index == self.active && self.mode == Mode::Browse;
            div()
                .id(("tab", index))
                .occlude()
                .h(scaled(30.))
                .min_w(scaled(120.))
                .max_w(scaled(200.))
                .flex_1()
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded_t(px(6.))
                .text_color(c(if active { TEXT } else { TEXT_2 }))
                .when(active, |tab| tab.bg(c(DECK)))
                .cursor_pointer()
                .when(!active, |tab| tab.hover(|style| style.bg(c(TAB_HOVER))))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.mode = Mode::Browse;
                    this.select_tab(index);
                    cx.notify();
                }))
                .child(icon("icons/folder.svg", 14., TEXT_2))
                .child(clipped(tab.label()).flex_1())
                .when(active, |tab| {
                    tab.child(
                        div()
                            .id(("close-tab", index))
                            .size(scaled(18.))
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .rounded(px(3.))
                            .cursor_pointer()
                            .hover(|style| style.bg(c(RAISED)))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.close_tab(index, cx);
                                cx.notify();
                            }))
                            .child(icon("icons/x.svg", 12., TEXT_2)),
                    )
                })
        });

        let control = |id: &'static str, path: &'static str, area: WindowControlArea| {
            div()
                .id(id)
                .occlude()
                .window_control_area(area)
                .w(px(46.))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .hover(move |style| {
                    style.bg(c(if area == WindowControlArea::Close {
                        CLOSE_HOVER
                    } else {
                        RAISED
                    }))
                })
                .child(icon(path, 14., TEXT_2))
        };

        div()
            .id("title-bar")
            .window_control_area(WindowControlArea::Drag)
            .h(px(title_bar_h()))
            .flex()
            .flex_none()
            .items_end()
            .bg(c(CHROME))
            .child(
                div()
                    .id("about")
                    .occlude()
                    .w(px(40.))
                    .h_full()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|style| style.bg(c(TAB_HOVER)))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.toggle_about();
                        cx.notify();
                    }))
                    .child(app_mark()),
            )
            .children(tabs)
            .child(
                div()
                    .id("new-tab")
                    .occlude()
                    .size(scaled(30.))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .rounded_t(px(6.))
                    .cursor_pointer()
                    .hover(|style| style.bg(c(TAB_HOVER)))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.mode = Mode::Browse;
                        this.new_tab();
                        cx.notify();
                    }))
                    .child(icon("icons/plus.svg", 14., TEXT_2)),
            )
            .child(div().flex_1().h_full())
            .children(self.render_update_pill(cx))
            .child(
                div()
                    .h_full()
                    .px(px(4.))
                    .flex()
                    .flex_none()
                    .items_center()
                    .child(
                        icon_button("settings-button", "icons/settings.svg", true)
                            .occlude()
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.toggle_settings(cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .h_full()
                    .flex()
                    .flex_none()
                    .child(control(
                        "minimize",
                        "icons/minus.svg",
                        WindowControlArea::Min,
                    ))
                    .child(control(
                        "maximize",
                        if window.is_maximized() {
                            "icons/copy.svg"
                        } else {
                            "icons/square.svg"
                        },
                        WindowControlArea::Max,
                    ))
                    .child(control("close", "icons/x.svg", WindowControlArea::Close)),
            )
    }

    fn render_toolbar(&self, width: f32, narrow: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = self.tab();
        let editing_path = self
            .input
            .as_ref()
            .filter(|input| input.kind == InputKind::Path);
        let editing_filter = self
            .input
            .as_ref()
            .filter(|input| matches!(input.kind, InputKind::Filter | InputKind::ScanFilter));
        let (filter, filter_hint) = if self.mode == Mode::Disk && self.scan.is_some() {
            (self.disk.filter.as_str(), t("Filter the scan"))
        } else {
            (tab.filter.as_str(), t("Filter this folder"))
        };

        let path_field = match editing_path {
            Some(input) => div()
                .flex_1()
                .min_w_0()
                .h(scaled(30.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .bg(c(HOLD))
                .border_1()
                .border_color(c(BONE))
                .font_family(MONO_FONT)
                .child(editing(&input.text, input.caret, input.selection()))
                .into_any_element(),
            None => {
                // Long paths keep their tail: the folders nearest to where you
                // are. Whatever does not fit collapses into one "…" crumb.
                let mut chain = special::crumbs(&tab.dir);
                let room = unscaled(width)
                    - match (tight(width), narrow) {
                        (true, _) => 640.,
                        (false, true) => 796.,
                        (false, false) => 876.,
                    };
                let crumb_width = |label: &str| label.chars().count() as f32 * 7.6 + 26.;
                let mut used = 0.;
                let mut first_shown = chain.len() - 1;
                for (index, (label, _)) in chain.iter().enumerate().rev() {
                    used += crumb_width(label);
                    if used > room && index != chain.len() - 1 {
                        break;
                    }
                    first_shown = index;
                }
                if first_shown > 0 {
                    let (_, hidden_path) = chain[first_shown - 1].clone();
                    chain.drain(..first_shown);
                    chain.insert(0, ("\u{2026}".to_string(), hidden_path));
                }
                let last = chain.len() - 1;
                let crumbs = chain
                    .into_iter()
                    .enumerate()
                    .flat_map(|(index, (label, path))| {
                        let crumb = div()
                            .id(("crumb", index))
                            .px(px(6.))
                            .h(scaled(22.))
                            .flex()
                            .flex_none()
                            .items_center()
                            .rounded(px(3.))
                            .cursor_pointer()
                            .text_color(c(if index == last { TEXT } else { TEXT_2 }))
                            .hover(|style| style.bg(c(RAISED)).text_color(c(TEXT)))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.mode = Mode::Browse;
                                this.navigate(path.clone(), None);
                                cx.notify();
                            }))
                            .child(label)
                            .into_any_element();
                        let separator = (index != last).then(|| {
                            icon("icons/chevron-right.svg", 12., TEXT_3).into_any_element()
                        });
                        std::iter::once(crumb).chain(separator)
                    });
                div()
                    .id("path")
                    .flex_1()
                    .min_w_0()
                    .h(scaled(30.))
                    .px(px(4.))
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .rounded(px(4.))
                    .bg(c(HOLD))
                    .border_1()
                    .border_color(c(LINE))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.edit_path();
                        cx.notify();
                    }))
                    .children(crumbs)
                    .into_any_element()
            }
        };

        let filter_field = div()
            .id("filter")
            .w(scaled(if narrow { 150. } else { 210. }))
            .h(scaled(30.))
            .px(px(8.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .rounded(px(4.))
            .bg(c(HOLD))
            .border_1()
            .border_color(c(if editing_filter.is_some() { BONE } else { LINE }))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.edit_filter();
                cx.notify();
            }))
            .child(icon("icons/search.svg", 14., TEXT_3))
            .child(match editing_filter {
                Some(input) => editing(&input.text, input.caret, input.selection()),
                None if filter.is_empty() => clipped(filter_hint).text_color(c(TEXT_3)),
                None => clipped(filter.to_string()),
            });

        let marked_total = self.marked_total();
        let segment = |id: &'static str, path: &'static str, label: &'static str, mode: Mode| {
            let on = self.mode == mode;
            div()
                .id(id)
                .h(scaled(28.))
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
                    this.set_mode(mode);
                    cx.notify();
                }))
                .child(icon(path, 14., if on { TEXT } else { TEXT_2 }))
                .when(on || !tight(width), |segment| segment.child(label))
        };

        let can_go_up = special::parent(&tab.dir).is_some();
        let bookmarked = self.is_bookmarked(&tab.dir);
        let fixed = self.is_fixed_bookmark(&tab.dir);
        div()
            .h(px(toolbar_h()))
            .px(px(8.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .bg(c(DECK))
            .border_b_1()
            .border_color(c(LINE))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(px(2.))
                    .child(
                        icon_button("back", "icons/arrow-left.svg", !tab.back.is_empty()).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.go_back();
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        icon_button("forward", "icons/arrow-right.svg", !tab.forward.is_empty())
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.go_forward();
                                cx.notify();
                            })),
                    )
                    .child(icon_button("up", "icons/arrow-up.svg", can_go_up).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.go_parent();
                            cx.notify();
                        }),
                    ))
                    .child(
                        icon_button("places", "icons/clock.svg", true)
                            .when(self.places.list.is_some(), |button| button.bg(c(RAISED)))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.toggle_places();
                                cx.notify();
                            })),
                    )
                    .child(
                        icon_button("find", "icons/search.svg", true)
                            .when(self.find.is_some(), |button| button.bg(c(RAISED)))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.toggle_find();
                                cx.notify();
                            })),
                    ),
            )
            .child(path_field)
            .child(
                div()
                    .id("bookmark")
                    .size(scaled(28.))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .when(bookmarked, |button| button.bg(c(RAISED)))
                    .when(!fixed, |button| {
                        button.cursor_pointer().hover(|style| style.bg(c(RAISED)))
                    })
                    .when(fixed, |button| button.opacity(0.45))
                    .child(icon(
                        "icons/star.svg",
                        16.,
                        match (bookmarked, fixed) {
                            (true, _) => TEXT,
                            (false, true) => TEXT_3,
                            (false, false) => TEXT_2,
                        },
                    ))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.toggle_bookmark(cx);
                        cx.notify();
                    })),
            )
            .child(filter_field)
            .child(
                div()
                    .p(px(2.))
                    .flex()
                    .flex_none()
                    .gap(px(2.))
                    .rounded(px(4.))
                    .bg(c(HOLD))
                    .border_1()
                    .border_color(c(LINE))
                    .child(segment(
                        "mode-browse",
                        "icons/columns-3.svg",
                        t("Browse"),
                        Mode::Browse,
                    ))
                    .child(segment(
                        "mode-disk",
                        "icons/layout-dashboard.svg",
                        t("Disk usage"),
                        Mode::Disk,
                    ))
                    .child(
                        segment(
                            "mode-deletion",
                            "icons/list-x.svg",
                            t("Deletion list"),
                            Mode::Deletion,
                        )
                        .when(!self.marks.is_empty(), |segment| {
                            segment.child(
                                div()
                                    .text_color(c(DANGER))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format_size(marked_total)),
                            )
                        }),
                    ),
            )
    }

    fn render_rail(&self, narrow: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let dir = &self.tab().dir;
        let heading = |label: &'static str| {
            div()
                .px(px(12.))
                .pt(px(12.))
                .pb(px(4.))
                .text_size(scaled(12.))
                .line_height(scaled(16.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(TEXT_3))
                .child(label)
        };

        let drives = self.drives.iter().enumerate().map(|(index, drive)| {
            let current = dir.starts_with(&drive.root);
            let root = drive.root.clone();
            let fraction = if drive.total > 0 {
                drive.used() as f32 / drive.total as f32
            } else {
                0.
            };
            div()
                .id(("drive", index))
                .mx(px(4.))
                .px(px(8.))
                .py(px(6.))
                .flex()
                .gap(px(8.))
                .rounded(px(3.))
                .cursor_pointer()
                .when(current, |row| row.bg(c(TRAIL)))
                .when(!current, |row| row.hover(|style| style.bg(c(HOVER))))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.mode = Mode::Browse;
                    this.open_place(root.clone(), cx);
                    cx.notify();
                }))
                .child(div().pt(px(1.)).child(icon(
                    if drive.removable {
                        "icons/usb.svg"
                    } else {
                        "icons/hard-drive.svg"
                    },
                    16.,
                    TEXT_2,
                )))
                .when(narrow, |row| {
                    row.flex_col().items_center().gap(px(4.)).child(
                        div()
                            .text_size(scaled(12.))
                            .line_height(scaled(14.))
                            .child(format!("{}:", drive.letter)),
                    )
                })
                .when(!narrow, |row| {
                    row.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(clipped(drive.display_name()))
                            .child(
                                clipped(tf!(
                                    "{} free of {}",
                                    format_size(drive.free),
                                    format_size(drive.total)
                                ))
                                .text_size(scaled(12.))
                                .line_height(scaled(16.))
                                .text_color(c(TEXT_2)),
                            )
                            .child(
                                div()
                                    .h(px(4.))
                                    .w_full()
                                    .rounded(px(2.))
                                    .bg(c(METER_TRACK))
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .h_full()
                                            .w(gpui::relative(fraction))
                                            .bg(c(FOLDER_METER)),
                                    ),
                            ),
                    )
                })
        });

        let clouds = self.clouds.iter().enumerate().map(|(index, cloud)| {
            let current = dir.starts_with(&cloud.path);
            let path = cloud.path.clone();
            div()
                .id(("cloud", index))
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
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.mode = Mode::Browse;
                    this.open_place(path.clone(), cx);
                    cx.notify();
                }))
                .child(icon("icons/cloud.svg", 16., TEXT_2))
                .when(!narrow, |row| row.child(clipped(cloud.name.clone())))
        });

        let bookmarks = self.bookmarks.iter().enumerate().map(|(index, bookmark)| {
            let current = dir == &bookmark.path;
            let path = bookmark.path.clone();
            div()
                .id(("bookmark", index))
                .mx(px(4.))
                .px(px(8.))
                .h(px(row_h()))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(3.))
                .cursor_pointer()
                .when(narrow, |row| row.justify_center())
                .when(current, |row| row.bg(c(TRAIL)))
                .when(!current, |row| row.hover(|style| style.bg(c(HOVER))))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.mode = Mode::Browse;
                    this.open_place(path.clone(), cx);
                    cx.notify();
                }))
                .child(icon(bookmark.icon, 16., TEXT_2))
                .when(!narrow, |row| {
                    row.child(clipped(crate::lang::t(bookmark.label)))
                })
        });

        let place = |id: (&'static str, usize), glyph: &'static str, path: &std::path::Path| {
            let current = places::same(dir, path);
            let go = path.to_path_buf();
            div()
                .id(id)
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
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.go_to_place(go.clone(), cx);
                    cx.notify();
                }))
                .child(icon(glyph, 16., TEXT_2))
                .when(!narrow, |row| {
                    row.child(clipped(places::name_of(path)).flex_1())
                })
        };
        let own = self.places.own.iter().enumerate().map(|(index, path)| {
            let group = gpui::SharedString::from(format!("own-bookmark-{index}"));
            place(("own-bookmark", index), "icons/star.svg", path)
                .group(group.clone())
                .when(!narrow, |row| {
                    row.child(
                        div()
                            .id(("remove-bookmark", index))
                            .size(scaled(18.))
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .rounded(px(3.))
                            .invisible()
                            .group_hover(group, |style| style.visible())
                            .cursor_pointer()
                            .hover(|style| style.bg(c(RAISED)))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.remove_bookmark(index, cx);
                                cx.notify();
                            }))
                            .child(icon("icons/x.svg", 12., TEXT_2)),
                    )
                })
        });
        let files = self.places.files.iter().enumerate().map(|(index, path)| {
            let group = gpui::SharedString::from(format!("pinned-file-{index}"));
            let name = places::name_of(path);
            let category = Category::from_name(&name);
            let show = path.clone();
            div()
                .id(("pinned-file", index))
                .group(group.clone())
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
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.show_pinned_file(show.clone(), cx);
                    cx.notify();
                }))
                .child(icon(category.icon(), 16., category.color()))
                .when(!narrow, |row| {
                    row.child(clipped(name).flex_1()).child(
                        div()
                            .id(("remove-pinned-file", index))
                            .size(scaled(18.))
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .rounded(px(3.))
                            .invisible()
                            .group_hover(group, |style| style.visible())
                            .cursor_pointer()
                            .hover(|style| style.bg(c(RAISED)))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.remove_pinned_file(index, cx);
                                cx.notify();
                            }))
                            .child(icon("icons/x.svg", 12., TEXT_2)),
                    )
                })
        });
        // Without their names the recent folders all look the same, so the
        // narrow rail leaves them to the list.
        let recent: Vec<_> = self
            .recent_folders()
            .take(if narrow { 0 } else { RECENT_IN_RAIL })
            .enumerate()
            .map(|(index, path)| place(("recent-place", index), "icons/clock.svg", path))
            .collect();

        div()
            .id("rail")
            .w(px(rail_width(self.width)))
            .h_full()
            .flex()
            .flex_none()
            .flex_col()
            .bg(c(DECK))
            .border_r_1()
            .border_color(c(LINE))
            .overflow_y_scroll()
            .when(!narrow, |rail| rail.child(heading(t("Drives"))))
            .when(narrow, |rail| rail.pt(px(8.)))
            .children(drives)
            .when(!narrow && !self.clouds.is_empty(), |rail| {
                rail.child(heading(t("Cloud")))
            })
            .children(clouds)
            .when(!narrow, |rail| rail.child(heading(t("Bookmarks"))))
            .when(narrow, |rail| {
                rail.child(div().my(px(8.)).mx(px(8.)).h(px(1.)).bg(c(LINE)))
            })
            .children(bookmarks)
            .child(self.render_bin_door(narrow, cx))
            .child(self.render_tags_door(narrow, cx))
            .children(own)
            .children(files)
            .when(!recent.is_empty(), |rail| {
                rail.child(heading(t("Recent"))).children(recent)
            })
    }

    fn render_status(&self, narrow: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = self.tab();
        let mut left: Vec<String> = Vec::new();
        match self.mode {
            Mode::Browse if self.viewer.is_some() => {
                let pixels = self.viewer.as_ref().and_then(|viewer| viewer.pixels());
                left.extend(pixels.map(|(width, height)| tf!("{} × {} pixels", width, height)));
                left.extend(tab.current().map(|entry| format_size(entry.size)));
            }
            Mode::Browse => {
                let items = files::plural(tab.view.len() as u64, "item", "items");
                let total = format_size(tab.folder_total);
                left.push(if tab.folder_total == 0 {
                    items
                } else if self.measuring(tab) {
                    // The folders still being measured are not in it yet.
                    tf!("{}, {} so far", items, total)
                } else {
                    format!("{items}, {total}")
                });
                if !tab.selected.is_empty() {
                    let size: u64 = tab
                        .entries
                        .iter()
                        .zip(&tab.sizes)
                        .filter(|(entry, _)| tab.selected.contains(&entry.path))
                        .filter_map(|(_, size)| *size)
                        .sum();
                    left.push(tf!(
                        "{} selected, {}",
                        tab.selected.len(),
                        format_size(size)
                    ));
                }
            }
            Mode::Disk => {
                if let Some(scan) = &self.scan {
                    left.push(tf!(
                        "{} in {}",
                        format_size(scan.total()),
                        files::plural(scan.node(crate::scan::ROOT).files, "file", "files")
                    ));
                }
            }
            Mode::Deletion => left.push(self.cleanup_summary()),
        }

        let own_clip = self.clipboard.as_ref().is_some_and(|clip| clip.own);
        let looks = self.choices.space == OnSpace::Look;
        let on_picture = tab
            .current()
            .is_some_and(|entry| !entry.is_dir && crate::app::is_previewable_image(&entry.name));
        let on_archive = !tab.packed && tab.current().is_some() && self.can_extract();
        let on_page = !tab.packed
            && tab.current().is_some_and(|entry| {
                !entry.is_dir && !entry.cloud && crate::app::page_and_source(&entry.name)
            });
        let source = if self.as_source {
            en!("Page")
        } else {
            en!("Source")
        };
        let hints: &[(&str, &str)] = match self.mode {
            _ if self.places.list.is_some() => &[
                ("Enter", en!("Go there")),
                ("Delete", en!("Forget it")),
                ("Esc", en!("Close")),
            ],
            _ if self.tags.list.is_some() => {
                match self.tags.list.as_ref().map(|list| &list.showing) {
                    Some(Showing::Give(_)) => &[
                        ("Enter", en!("Put it on, or take it off")),
                        ("Esc", en!("Close")),
                    ],
                    Some(Showing::Of(_)) => &[
                        ("Enter", en!("Show in its folder")),
                        ("Delete", en!("Take the tag off")),
                        ("Backspace", en!("Every tag")),
                        ("Esc", en!("Close")),
                    ],
                    _ => &[
                        ("Enter", en!("The files that have it")),
                        ("Esc", en!("Close")),
                    ],
                }
            }
            _ if self.compare.is_some() => &[
                ("Enter", en!("Copy")),
                ("Tab", en!("Which way")),
                ("Space", en!("Leave out")),
                ("M", en!("Mark what is extra")),
                ("F5", en!("Compare again")),
                ("Esc", en!("Close")),
            ],
            _ if self.find.is_some() && self.choosing_scan() => {
                &[("Enter", en!("Scan the drive")), ("Esc", en!("Close"))]
            }
            _ if self.find.is_some() => &[
                ("Enter", en!("Show in its folder")),
                ("↑ ↓", en!("Move")),
                ("Esc", en!("Close")),
            ],
            _ if self.palette.as_ref().is_some_and(|palette| palette.asking) => {
                &[("Esc", en!("Leave its keys as they are"))]
            }
            _ if self.palette.is_some() => &[
                ("Enter", en!("Run it")),
                ("F2", en!("Change its keys")),
                ("Delete", en!("Its own keys again")),
                ("Esc", en!("Close")),
            ],
            Mode::Browse if self.viewer.is_some() => &[
                ("← →", en!("Previous, next")),
                ("Esc", en!("Close")),
                ("+ -", en!("Zoom")),
                ("0", en!("Fit")),
                ("1", en!("Real size")),
                ("R", en!("Turn")),
                ("O", en!("Open in its program")),
                (
                    "P",
                    if self.viewer.as_ref().is_some_and(|viewer| viewer.playing) {
                        en!("Stop the slideshow")
                    } else {
                        en!("Slideshow")
                    },
                ),
                ("M", en!("Mark for deletion")),
            ],
            Mode::Browse if self.in_archive() => &[
                ("Enter", en!("Open the folder")),
                ("E", en!("Extract")),
                ("Backspace", en!("Back")),
                ("Space", en!("Select")),
                ("/", en!("Filter")),
                ("V", en!("Layout")),
            ],
            Mode::Browse if self.in_bin() => &[
                ("R", en!("Restore")),
                ("Del", en!("Delete for good")),
                ("Space", en!("Select")),
                ("Ctrl+A", en!("Select all")),
                ("/", en!("Filter")),
                ("Ctrl+B", en!("Back")),
            ],
            Mode::Browse if self.typing_search() => &[
                ("Enter", en!("Search")),
                ("Tab", en!("Names or contents")),
                ("Esc", en!("Cancel")),
            ],
            Mode::Browse if tab.sweep.is_some() && self.jobs.is_empty() => &[
                ("Ctrl+Enter", en!("Show in its folder")),
                ("Esc", en!("Back to the folder")),
                ("M", en!("Mark for deletion")),
                ("Space", en!("Select")),
                ("/", en!("Filter")),
                ("F5", en!("Look again")),
            ],
            Mode::Browse
                if self.wide && self.previews.slides().is_some_and(|slides| slides > 1) =>
            {
                &[
                    ("Esc", en!("Back to the lists")),
                    (", .", en!("Previous, next slide")),
                    ("↑ ↓", en!("Other files")),
                    ("I", en!("Details")),
                    ("M", en!("Mark for deletion")),
                ]
            }
            Mode::Browse if self.wide && self.previews.sheets().is_some() => &[
                ("Esc", en!("Back to the lists")),
                (", .", en!("Previous, next sheet")),
                ("Ctrl+← ↑ ↓ →", en!("Scroll the sheet")),
                ("↑ ↓", en!("Other files")),
                ("I", en!("Details")),
                ("M", en!("Mark for deletion")),
            ],
            Mode::Browse if self.wide && on_page && self.previews.page_scrolls() => &[
                ("Esc", en!("Back to the lists")),
                ("C", source),
                (", .", en!("Back, forward in the document")),
                ("↑ ↓", en!("Other files")),
                ("I", en!("Details")),
                ("M", en!("Mark for deletion")),
            ],
            Mode::Browse if self.wide && on_page => &[
                ("Esc", en!("Back to the lists")),
                ("C", source),
                ("↑ ↓", en!("Other files")),
                ("I", en!("Details")),
                ("M", en!("Mark for deletion")),
            ],
            Mode::Browse if self.wide && self.previews.page_scrolls() => &[
                ("Esc", en!("Back to the lists")),
                (", .", en!("Back, forward in the document")),
                ("↑ ↓", en!("Other files")),
                ("I", en!("Details")),
                ("M", en!("Mark for deletion")),
            ],
            Mode::Browse if self.wide && !on_picture => &[
                ("Esc", en!("Back to the lists")),
                ("↑ ↓", en!("Other files")),
                ("I", en!("Details")),
                ("M", en!("Mark for deletion")),
            ],
            Mode::Browse if !self.jobs.is_empty() => &[
                ("Esc", en!("Stop")),
                ("Ctrl+J", en!("Copies")),
                ("M", en!("Mark for deletion")),
                ("Space", en!("Select")),
                ("/", en!("Filter")),
            ],
            Mode::Browse if self.media.as_ref().is_some_and(|media| media.state.loaded) => &[
                (
                    "P",
                    if self.media.as_ref().is_some_and(|media| media.state.playing) {
                        en!("Pause")
                    } else {
                        en!("Play")
                    },
                ),
                (", .", en!("Back, forward 10 s")),
                ("- +", en!("Volume")),
                ("F", en!("Fill the window")),
                ("I", en!("Details")),
                ("M", en!("Mark for deletion")),
                ("Space", en!("Select")),
                ("/", en!("Filter")),
            ],
            Mode::Browse if self.pdf.as_ref().is_some_and(|pdf| pdf.pages > 1) => &[
                (", .", en!("Previous, next page")),
                ("F", en!("Fill the window")),
                ("I", en!("Details")),
                ("M", en!("Mark for deletion")),
                ("Space", en!("Select")),
                ("F2", en!("Rename")),
                ("/", en!("Filter")),
            ],
            Mode::Browse if self.previews.sums.is_some() => &[
                (
                    "#",
                    match self
                        .previews
                        .sums
                        .as_ref()
                        .map(|sums| (&sums.state, sums.next))
                    {
                        Some((SumState::Done(_), Sum::Sha256)) => en!("Copy SHA-256"),
                        Some((SumState::Done(_), Sum::Md5)) => en!("Copy MD5"),
                        _ => en!("Checksums"),
                    },
                ),
                ("M", en!("Mark for deletion")),
                ("Space", en!("Select")),
                ("F2", en!("Rename")),
                ("/", en!("Filter")),
            ],
            Mode::Browse if on_archive && tab.selected.is_empty() && !own_clip => &[
                ("Enter", en!("Look inside")),
                ("E", en!("Extract here")),
                ("M", en!("Mark for deletion")),
                ("Space", en!("Select")),
                ("F2", en!("Rename")),
                ("/", en!("Filter")),
            ],
            Mode::Browse if self.previews.hex.as_ref().is_some_and(|hex| hex.scrolls()) => &[
                (", .", en!("Back, forward in the bytes")),
                ("F", en!("Fill the window")),
                ("I", en!("Details")),
                ("#", en!("Checksums")),
                ("M", en!("Mark for deletion")),
                ("Space", en!("Select")),
                ("F2", en!("Rename")),
                ("/", en!("Filter")),
            ],
            Mode::Browse if self.previews.slides().is_some_and(|slides| slides > 1) => &[
                (", .", en!("Previous, next slide")),
                ("F", en!("Fill the window")),
                ("I", en!("Details")),
                ("#", en!("Checksums")),
                ("M", en!("Mark for deletion")),
                ("Space", en!("Select")),
                ("F2", en!("Rename")),
                ("/", en!("Filter")),
            ],
            Mode::Browse if self.previews.sheets().is_some() => &[
                (", .", en!("Previous, next sheet")),
                ("Ctrl+← ↑ ↓ →", en!("Scroll the sheet")),
                ("F", en!("Fill the window")),
                ("I", en!("Details")),
                ("#", en!("Checksums")),
                ("M", en!("Mark for deletion")),
                ("Space", en!("Select")),
                ("F2", en!("Rename")),
                ("/", en!("Filter")),
            ],
            Mode::Browse if on_page && self.previews.page_scrolls() => &[
                ("C", source),
                (", .", en!("Back, forward in the document")),
                ("F", en!("Fill the window")),
                ("I", en!("Details")),
                ("#", en!("Checksums")),
                ("M", en!("Mark for deletion")),
                ("Space", en!("Select")),
                ("F2", en!("Rename")),
                ("/", en!("Filter")),
            ],
            Mode::Browse if self.previews.page_scrolls() => &[
                (", .", en!("Back, forward in the document")),
                ("F", en!("Fill the window")),
                ("I", en!("Details")),
                ("#", en!("Checksums")),
                ("M", en!("Mark for deletion")),
                ("Space", en!("Select")),
                ("F2", en!("Rename")),
                ("/", en!("Filter")),
            ],
            Mode::Browse if self.tab().other.is_some() && !own_clip => &[
                ("Tab", en!("Other pane")),
                ("Ctrl+Shift+C", en!("Copy across")),
                ("Ctrl+Shift+X", en!("Move across")),
                ("F3", en!("Close the other pane")),
                ("M", en!("Mark for deletion")),
                ("/", en!("Filter")),
            ],
            Mode::Browse if own_clip => &[
                ("Ctrl+V", en!("Paste")),
                ("Esc", en!("Forget")),
                ("M", en!("Mark for deletion")),
                ("Space", en!("Select")),
                ("F2", en!("Rename")),
                ("/", en!("Filter")),
            ],
            Mode::Browse if !tab.selected.is_empty() => &[
                ("Ctrl+A", en!("Select all")),
                ("Ctrl+I", en!("Invert")),
                ("Esc", en!("Select nothing")),
                ("M", en!("Mark for deletion")),
                ("Ctrl+C", en!("Copy")),
                ("Z", en!("Compress to zip")),
                ("F2", en!("Rename")),
            ],
            Mode::Browse if on_picture && self.enter_fills() => &[
                ("Enter", en!("Fill the window")),
                ("M", en!("Mark for deletion")),
                ("Space", en!("Select")),
                ("V", en!("Layout")),
                ("/", en!("Filter")),
            ],
            Mode::Browse if on_picture => &[
                ("F", en!("Fill the window")),
                ("Enter", en!("Open")),
                ("M", en!("Mark for deletion")),
                ("Space", en!("Select")),
                ("V", en!("Layout")),
                ("/", en!("Filter")),
            ],
            Mode::Browse if tab.layout == Layout::Grid => &[
                ("Enter", en!("Open")),
                ("Backspace", en!("Up a folder")),
                ("V", en!("Layout")),
                ("M", en!("Mark for deletion")),
                ("Space", en!("Select")),
                ("F2", en!("Rename")),
                ("/", en!("Filter")),
            ],
            Mode::Browse if on_page && self.as_source => &[
                ("C", source),
                ("W", en!("Wrap lines")),
                ("F", en!("Fill the window")),
                ("I", en!("Details")),
                ("#", en!("Checksums")),
                ("M", en!("Mark for deletion")),
                ("Space", en!("Select")),
                ("F2", en!("Rename")),
                ("/", en!("Filter")),
            ],
            Mode::Browse if on_page => &[
                ("C", source),
                ("F", en!("Fill the window")),
                ("I", en!("Details")),
                ("#", en!("Checksums")),
                ("M", en!("Mark for deletion")),
                ("Space", en!("Select")),
                ("F2", en!("Rename")),
                ("/", en!("Filter")),
            ],
            Mode::Browse => &[
                ("Enter", en!("Open")),
                ("O", en!("Open in its program")),
                ("M", en!("Mark for deletion")),
                ("Space", en!("Select")),
                ("F", en!("Fill the window")),
                ("I", en!("Details")),
                ("W", en!("Wrap lines")),
                ("Ctrl+C", en!("Copy")),
                ("F2", en!("Rename")),
                ("Z", en!("Compress to zip")),
                ("F3", en!("Second pane")),
                ("V", en!("Layout")),
                ("/", en!("Filter")),
                ("Ctrl+F", en!("Search")),
                ("#", en!("Checksums")),
                ("T", en!("Tag")),
                ("Ctrl+G", en!("Go to")),
                ("Ctrl+P", en!("Find")),
                ("Ctrl+D", en!("Bookmark")),
                ("Ctrl+2", en!("Disk usage")),
                ("Alt+Enter", en!("Properties")),
                ("Y", en!("Copy path")),
                ("Ctrl+Shift+T", en!("Terminal")),
                ("B", en!("Pin")),
            ],
            Mode::Disk if self.choosing_scan() => &[
                ("Enter", en!("Scan the open folder")),
                ("C", en!("Scan the drive with that letter")),
                ("Shift+C", en!("Fast scan, as administrator")),
                ("Ctrl+A", en!("Scan every drive")),
                ("Ctrl+O", en!("Open a saved scan")),
            ],
            Mode::Disk if self.scanning.is_some() => &[
                ("Esc", en!("Stop the scan")),
                ("M", en!("Mark for deletion")),
                ("Z", en!("Zoom the map")),
                ("/", en!("Filter")),
                ("Tab", en!("Next list")),
                ("Enter", en!("Show in browse")),
            ],
            Mode::Disk if self.compared_with().is_some() => &[
                ("C", en!("Stop comparing")),
                ("Shift+C", en!("Compare with another scan")),
                ("M", en!("Mark for deletion")),
                ("Z", en!("Zoom the map")),
                ("/", en!("Filter")),
                ("Tab", en!("Next list")),
                ("Enter", en!("Show in browse")),
                ("F5", en!("Rescan")),
            ],
            Mode::Disk => &[
                ("M", en!("Mark for deletion")),
                ("Z", en!("Zoom the map")),
                ("/", en!("Filter")),
                ("Tab", en!("Next list")),
                ("Enter", en!("Show in browse")),
                ("A", en!("By age")),
                ("C", en!("Compare")),
                ("Ctrl+P", en!("Find")),
                ("Ctrl+S", en!("Export")),
                ("F5", en!("Rescan")),
            ],
            Mode::Deletion => self.cleanup_hints(),
        };
        let drive = self
            .drives
            .iter()
            .find(|drive| tab.dir.starts_with(&drive.root))
            .map(|drive| {
                tf!(
                    "{}: {} free of {}",
                    drive.letter,
                    format_size(drive.free),
                    format_size(drive.total)
                )
            });
        let marked = (!self.marks.is_empty()).then(|| {
            tf!(
                "{} marked, {}",
                self.marks.len(),
                format_size(self.marked_total())
            )
        });
        let update_hint = matches!(
            self.updates.state,
            UpdateState::Ready { .. } | UpdateState::Blocked { .. }
        );

        // A hint the edge of the window would cut is left out, and so are
        // the ones after it. The widths are those of the average letter.
        let text_width = |text: &str| text.chars().count() as f32 * 6.2 * text_scale();
        let hint_width = |key: &str, label: &str| {
            key.chars().count() as f32 * 6.4 * text_scale() + 15. + text_width(label) + 16.
        };
        let taken: f32 = left
            .iter()
            .chain(&marked)
            .chain(&drive)
            .map(|text| text_width(text) + 16.)
            .sum();
        // The keys of a list are its own. The others are named as the
        // user's keys leave them, and a command left without one has no hint.
        let listing = self.places.list.is_some()
            || self.find.is_some()
            || self.tags.list.is_some()
            || self.compare.is_some()
            || self.palette.is_some();
        let hints: Vec<(String, &str)> = hints
            .iter()
            .filter_map(|&hinted| {
                // Space that looks leaves selecting to Insert.
                let (key, label) = match hinted {
                    ("Space", "Select") if looks => ("Insert", en!("Select")),
                    other => other,
                };
                let key = if listing {
                    key.to_string()
                } else {
                    self.key_now(key)?
                };
                Some((key, crate::lang::t(label)))
            })
            .collect();
        let update_key = self.key_now("F1").unwrap_or_default();
        // The way to every command stays at the end of the bar, whatever
        // else has to go, under the shortest of its keys.
        let commands_key = self
            .keys
            .of(commands::find(commands::SHOW_COMMANDS))
            .into_iter()
            .map(commands::label)
            .min_by_key(|key| key.chars().count())
            .unwrap_or_default();
        let mut room = self.width
            - 24.
            - taken
            - if listing {
                0.
            } else {
                hint_width(&commands_key, t("Commands"))
            }
            - if marked.is_some() { 17. } else { 0. }
            - if self.shown_job().is_some() {
                380. * text_scale()
            } else {
                0.
            }
            - if update_hint {
                hint_width(&update_key, t("Update"))
            } else {
                0.
            };
        let fitting = hints
            .iter()
            .take_while(|(key, label)| {
                room -= hint_width(key, label);
                room >= 0.
            })
            .count();
        // A notice is one sentence, and needs the room the hints take.
        let shown = if narrow || self.notice.is_some() {
            fitting.min(2)
        } else {
            fitting
        };

        div()
            .h(px(status_h()))
            .px(px(12.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(16.))
            .bg(c(DECK))
            .border_t_1()
            .border_color(c(LINE))
            .text_size(scaled(12.))
            .line_height(scaled(16.))
            .text_color(c(TEXT_2))
            .children(left.into_iter().map(|text| div().flex_none().child(text)))
            .when_some(marked, |bar, marked| {
                bar.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(5.))
                        .text_color(c(DANGER))
                        .child(icon("icons/trash-2.svg", 12., DANGER))
                        .child(marked),
                )
            })
            .child(match (self.shown_job(), &self.notice) {
                (Some(job), _) => self.render_job_status(job, cx),
                (None, Some(notice)) => clipped(notice.clone()).flex_1().text_color(c(TEXT)),
                (None, None) => div().flex_1(),
            })
            .when_some(drive, |bar, drive| {
                bar.child(div().flex_none().child(drive))
            })
            .when(update_hint, |bar| bar.child(hint(update_key, t("Update"))))
            .children(
                hints
                    .into_iter()
                    .take(shown)
                    .map(|(key, label)| hint(key, label)),
            )
            .when(!listing, |bar| {
                bar.child(
                    hint(commands_key, t("Commands"))
                        .id("show-commands")
                        .cursor_pointer()
                        .hover(|style| style.text_color(c(TEXT)))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.toggle_palette();
                            cx.notify();
                        })),
                )
            })
    }

    /// What can be done to the entry under the cursor, opened with a right
    /// click, the Menu key or Shift+F10.
    fn render_menu(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(menu) = &self.menu else {
            return div().into_any_element();
        };
        let width = 248. * text_scale();
        let lines = menu.items.iter().filter(|item| item.is_none()).count() as f32;
        let height = (menu.items.len() as f32 - lines) * row_h() + lines * 9. + 10.;
        let size = window.viewport_size();
        let left = menu.x.min(f32::from(size.width) - width - 8.).max(8.);
        let top = menu.y.min(f32::from(size.height) - height - 8.).max(8.);
        let room = f32::from(size.height) - 16.;

        let rows = menu.items.iter().enumerate().map(|(index, item)| {
            let Some(action) = *item else {
                return div()
                    .my(px(4.))
                    .h(px(1.))
                    .flex_none()
                    .bg(c(LINE))
                    .into_any_element();
            };
            let enabled = self.action_enabled(action);
            let focused = index == menu.focused && enabled;
            let label = match (enabled, focused, action) {
                (false, _, _) => TEXT_3,
                (true, true, Action::DeleteForever) => DANGER_ON_BONE,
                (true, true, _) => ON_BONE,
                (true, false, Action::DeleteForever) => DANGER,
                (true, false, _) => TEXT,
            };
            div()
                .id(("menu-item", index))
                .h(px(row_h()))
                .flex_none()
                .mx(px(4.))
                .px(px(8.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(16.))
                .rounded(px(3.))
                .text_color(c(label))
                .when(focused, |row| row.bg(c(BONE)))
                .when(enabled, |row| row.cursor_pointer())
                .when(enabled && !focused, |row| {
                    row.hover(|style| style.bg(c(HOVER)))
                })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if this.action_enabled(action) {
                        this.menu = None;
                        this.run_action(action, cx);
                    }
                    cx.notify();
                }))
                .child(if action == Action::Pin && self.current_is_pinned() {
                    t("Take out of the rail")
                } else {
                    action.label()
                })
                .child(
                    div()
                        .font_family(MONO_FONT)
                        .text_size(scaled(11.))
                        .text_color(c(if focused { ON_BONE_2 } else { TEXT_3 }))
                        .child(self.key_now(self.key_of(action)).unwrap_or_default()),
                )
                .into_any_element()
        });

        div()
            .id("menu-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("menu")
                    .occlude()
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(width))
                    .max_h(px(room))
                    .overflow_y_scroll()
                    .track_scroll(&menu.scroll)
                    .py(px(4.))
                    .flex()
                    .flex_col()
                    .rounded(px(6.))
                    .bg(c(DECK))
                    .border_1()
                    .border_color(c(LINE_2))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .children(rows),
            )
            .into_any_element()
    }

    /// The one place an update speaks up by itself: a small control in the
    /// title bar, there only while there is something to say.
    fn render_update_pill(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (glyph, label, fraction) = match &self.updates.state {
            UpdateState::Idle => return None,
            UpdateState::Downloading { progress, .. } => {
                let done = progress.done.load(Ordering::Relaxed) as f32;
                let total = progress.total.load(Ordering::Relaxed) as f32;
                let fraction = if total > 0. {
                    (done / total).min(1.)
                } else {
                    0.
                };
                (
                    "icons/download.svg",
                    tf!("Downloading update {}%", format!("{:.0}", fraction * 100.)),
                    Some(fraction),
                )
            }
            UpdateState::Ready { .. } => (
                "icons/refresh-cw.svg",
                t("Restart to update").to_string(),
                None,
            ),
            UpdateState::Blocked { .. } => (
                "icons/download.svg",
                t("Update available").to_string(),
                None,
            ),
            UpdateState::Failed { .. } => (
                "icons/triangle-alert.svg",
                t("Update failed").to_string(),
                None,
            ),
            UpdateState::Restarting => (
                "icons/refresh-cw.svg",
                t("Restarting\u{2026}").to_string(),
                None,
            ),
        };
        let ready = matches!(self.updates.state, UpdateState::Ready { .. });
        Some(
            div()
                .h_full()
                .px(px(8.))
                .flex()
                .flex_none()
                .items_center()
                .child(
                    div()
                        .id("update")
                        .occlude()
                        .h(scaled(24.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(c(LINE_2))
                        .bg(c(RAISED))
                        .text_size(scaled(12.))
                        .line_height(scaled(16.))
                        .cursor_pointer()
                        .hover(|style| style.bg(c(RAISED_HOVER)))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if ready {
                                this.restart_to_update(cx);
                            } else {
                                this.toggle_about();
                            }
                            cx.notify();
                        }))
                        .child(icon(glyph, 14., TEXT))
                        .child(label)
                        .when_some(fraction, |pill, fraction| {
                            pill.child(meter(fraction, 48., 4., BONE, METER_TRACK))
                        }),
                ),
        )
    }

    /// Which version this is and how it keeps itself up to date. Opened from
    /// the app mark or with F1.
    fn render_about(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let actions = self.update_actions();
        let focused = self.updates.panel.unwrap_or(0).min(actions.len() - 1);
        let is_focused = |action: UpdateAction| actions.get(focused) == Some(&action);
        let run = |action: UpdateAction| {
            cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.run_update_action(action, cx);
                let position = this
                    .update_actions()
                    .iter()
                    .position(|other| *other == action);
                if let (Some(panel), Some(position)) = (&mut this.updates.panel, position) {
                    *panel = position;
                }
                cx.notify();
            })
        };

        let track = |track: Track, id: &'static str| {
            let on = self.updates.track == track;
            div()
                .id(id)
                .h(scaled(24.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(3.))
                .cursor_pointer()
                .border_1()
                .border_color(c(if is_focused(UpdateAction::Track(track)) {
                    BONE
                } else if on {
                    RAISED
                } else {
                    HOLD
                }))
                .text_color(c(if on { TEXT } else { TEXT_2 }))
                .when(on, |segment| segment.bg(c(RAISED)))
                .when(!on, |segment| segment.hover(|style| style.bg(c(HOVER))))
                .on_click(run(UpdateAction::Track(track)))
                .child(track.label())
        };

        let main = actions
            .iter()
            .copied()
            .find(|action| matches!(action, UpdateAction::Check | UpdateAction::Restart));
        let blocked = matches!(self.updates.state, UpdateState::Blocked { .. });
        let fraction = match &self.updates.state {
            UpdateState::Downloading { progress, .. } => {
                let total = progress.total.load(Ordering::Relaxed);
                Some(if total > 0 {
                    progress.done.load(Ordering::Relaxed) as f32 / total as f32
                } else {
                    0.
                })
            }
            _ => None,
        };

        div()
            .id("about-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.updates.panel = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("about-panel")
                    .occlude()
                    .absolute()
                    .top(px(title_bar_h() - 2.))
                    .left(px(8.))
                    .w(scaled(340.))
                    .p(px(16.))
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
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(app_mark())
                            .child(
                                div()
                                    .text_size(scaled(17.))
                                    .line_height(scaled(22.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Estiba"),
                            )
                            .child(
                                clipped(update::RUNNING)
                                    .flex_1()
                                    .pt(px(2.))
                                    .font_family(MONO_FONT)
                                    .text_size(scaled(12.))
                                    .text_color(c(TEXT_2)),
                            ),
                    )
                    .when(self.updates.running.is_some(), |panel| {
                        panel.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(div().text_color(c(TEXT_2)).child(t("Updates")))
                                .child(
                                    div()
                                        .p(px(2.))
                                        .flex()
                                        .gap(px(2.))
                                        .rounded(px(4.))
                                        .bg(c(HOLD))
                                        .border_1()
                                        .border_color(c(LINE))
                                        .child(track(Track::Stable, "track-stable"))
                                        .child(track(Track::Nightly, "track-nightly")),
                                ),
                        )
                    })
                    .child(div().text_color(c(TEXT_2)).child(self.update_status()))
                    .when_some(fraction, |panel, fraction| {
                        panel.child(
                            div()
                                .h(px(4.))
                                .w_full()
                                .rounded(px(2.))
                                .bg(c(METER_TRACK))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(gpui::relative(fraction.clamp(0., 1.)))
                                        .bg(c(BONE)),
                                ),
                        )
                    })
                    .child(
                        div()
                            .pt(px(2.))
                            .flex()
                            .gap(px(8.))
                            .when_some(main, |row, action| {
                                let restart = action == UpdateAction::Restart;
                                row.child(
                                    button(
                                        "about-main",
                                        match action {
                                            UpdateAction::Restart => t("Restart to update"),
                                            _ if self.updates.checking => t("Checking\u{2026}"),
                                            _ if matches!(
                                                self.updates.state,
                                                UpdateState::Failed { .. }
                                            ) =>
                                            {
                                                t("Try again")
                                            }
                                            _ => t("Check for updates"),
                                        },
                                        if restart {
                                            ButtonKind::Primary
                                        } else {
                                            ButtonKind::Plain
                                        },
                                        is_focused(action),
                                    )
                                    .on_click(run(action)),
                                )
                            })
                            .child(
                                button(
                                    "about-releases",
                                    t("Release page"),
                                    if blocked {
                                        ButtonKind::Primary
                                    } else {
                                        ButtonKind::Plain
                                    },
                                    is_focused(UpdateAction::ReleasePage),
                                )
                                .on_click(run(UpdateAction::ReleasePage)),
                            ),
                    ),
            )
    }
}

/// Three blocks of a treemap, as in the app icon.
fn app_mark() -> impl IntoElement {
    let block = |x: f32, y: f32, w: f32, h: f32, color: u32| {
        div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .h(px(h))
            .rounded(px(1.))
            .bg(c(color))
    };
    div()
        .relative()
        .size(px(16.))
        .child(block(1., 1., 8., 14., BONE))
        .child(block(10., 1., 5., 8., Category::Audio.color()))
        .child(block(10., 10., 5., 5., Category::Images.color()))
}

/// Shared by the size meters in rows.
pub fn share_meter(size: Option<u64>, total: u64, fill: u32, on_bone: bool) -> impl IntoElement {
    let fraction = match size {
        Some(size) if total > 0 => size as f32 / total as f32,
        _ => 0.,
    };
    meter(
        fraction,
        32.,
        4.,
        if on_bone && fill == FOLDER_METER {
            ON_BONE_2
        } else {
            fill
        },
        if on_bone {
            METER_TRACK_ON_BONE
        } else {
            METER_TRACK
        },
    )
}
