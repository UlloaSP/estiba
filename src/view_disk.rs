//! Disk usage mode: size-sorted tree, treemap, file types, largest files.

use std::{
    rc::Rc,
    sync::{Arc, atomic::Ordering},
};

use chrono::{DateTime, Local};
use gpui::{
    AnyElement, App, Bounds, ClickEvent, ContentMask, Context, FontWeight, Hsla,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement,
    PathBuilder, Pixels, Point, ScrollEvent, SharedString, StatefulInteractiveElement, Styled,
    TextAlign, TextRun, Window, canvas, div, fill, font, point, prelude::FluentBuilder, px, quad,
    size, uniform_list,
};

use crate::{
    app::{Estiba, TileCache},
    disk::{self, FILES_SHOWN, Pane},
    files::{self, format_count, format_size},
    lang::{t, tc, tf, tn},
    query::Query,
    scan::{self, Scan},
    theme::*,
    treemap::{self, FREE_SPACE, Rect, Tile, TileKind},
    ui::{ButtonKind, button, clipped, icon, list_item, meter},
};

fn panel_title(label: &'static str) -> gpui::Div {
    div()
        .px(px(12.))
        .h(scaled(32.))
        .flex()
        .flex_none()
        .items_center()
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

fn column_label(label: &'static str, width: f32) -> gpui::Div {
    div()
        .w(scaled(width))
        .flex_none()
        .flex()
        .justify_end()
        .child(label)
}

fn small_cell(text: impl Into<SharedString>, width: f32, color: u32) -> gpui::Div {
    div()
        .w(scaled(width))
        .flex_none()
        .flex()
        .justify_end()
        .text_size(scaled(12.))
        .line_height(scaled(16.))
        .text_color(c(color))
        .child(text.into())
}

fn found_so_far(scanning: &crate::app::Scanning) -> String {
    let files = scanning.progress.files.load(Ordering::Relaxed);
    let bytes = scanning.progress.bytes.load(Ordering::Relaxed);
    match scanning.expected {
        Some(expected) => tf!(
            "{} of {} found in {}",
            format_size(bytes),
            format_size(expected),
            files::plural(files, "file", "files")
        ),
        None => tf!(
            "{} found in {}",
            format_size(bytes),
            files::plural(files, "file", "files")
        ),
    }
}

impl Estiba {
    pub fn render_disk(&self, width: f32, short: bool, cx: &mut Context<Self>) -> AnyElement {
        let narrow = narrow(width);
        // Wide enough for the tree to give a column to the space on disk.
        let roomy = unscaled(width) >= 1440.;
        let live = match &self.scanning {
            Some(scanning) if scanning.before.is_none() => {
                return self.render_scanning(scanning, cx).into_any_element();
            }
            Some(scanning) => Some(self.live_row(scanning, cx)),
            None => None,
        };
        let (Some(whole), Some(scan)) = (self.scan.clone(), self.shown_scan()) else {
            return self.render_scan_chooser(cx).into_any_element();
        };
        let narrowed = self.disk.filtered.is_some();

        let finished = DateTime::<Local>::from(scan.finished).format("%H:%M");
        let place = files::place_name(&scan.root);
        let nothing = narrowed && scan.node(scan::ROOT).files == 0;
        let mut summary = if nothing {
            tf!(
                "Nothing matches, out of {} in {}",
                format_size(whole.total()),
                place
            )
        } else if narrowed {
            tf!(
                "{} in {} match, out of {} in {}",
                format_size(scan.total()),
                files::plural(scan.node(scan::ROOT).files, "file", "files"),
                format_size(whole.total()),
                place
            )
        } else if self.scan_free > 0 {
            tf!(
                "{} in {}, {} on disk, {} free",
                format_size(scan.total()),
                place,
                format_size(scan.node(scan::ROOT).allocated),
                format_size(self.scan_free)
            )
        } else {
            tf!(
                "{} in {}, {} on disk",
                format_size(scan.total()),
                place,
                format_size(scan.node(scan::ROOT).allocated)
            )
        };
        let earlier = self.compared_with().filter(|_| !nothing);
        let table = scan.from_table;
        let how = match &self.disk.opened_from {
            _ if earlier.is_some() => None,
            Some(file) => Some(tf!(
                "Opened from {}, scanned on {}.",
                file.file_name().unwrap_or_default().to_string_lossy(),
                DateTime::<Local>::from(scan.finished).format(t("%Y-%m-%d at %H:%M"))
            )),
            None if self.disk.missed && table => Some(tf!(
                "Read from the file table at {}. Some changes since were missed: rescan to catch up.",
                finished
            )),
            None if self.disk.missed => Some(tf!(
                "Scanned at {}. Some changes since were missed: rescan to catch up.",
                finished
            )),
            None if self.scan_is_followed() && table => Some(tf!(
                "Read from the file table at {} and kept up to date.",
                finished
            )),
            None if self.scan_is_followed() => {
                Some(tf!("Scanned at {} and kept up to date.", finished))
            }
            None if table => Some(tf!(
                "Read from the file table at {} in {} s.",
                finished,
                format!("{:.1}", scan.elapsed.as_secs_f32())
            )),
            None => Some(tf!(
                "Scanned at {} in {} s.",
                finished,
                format!("{:.1}", scan.elapsed.as_secs_f32())
            )),
        };
        if let Some(how) = how {
            summary.push_str(". ");
            summary.push_str(&how);
        }
        if scan.unreadable > 0 && earlier.is_none() {
            summary.push(' ');
            summary.push_str(&tn!(
                scan.unreadable,
                "{} folder could not be opened.",
                "{} folders could not be opened."
            ));
        }
        if let Some(earlier) = earlier {
            let then = DateTime::<Local>::from(earlier.finished);
            let when = if then.date_naive() == Local::now().date_naive() {
                then.format(t("at %H:%M"))
            } else {
                then.format(t("on %Y-%m-%d"))
            };
            let was = self.changes().and_then(|sizes| sizes.first().copied());
            match was.map(|was| disk::growth(scan.total(), was)) {
                None => {
                    summary.push_str(". ");
                    summary.push_str(&tf!("Comparing with the scan made {}.", when));
                }
                Some(change) => {
                    summary.push_str(", ");
                    summary.push_str(&match change {
                        0 => tf!("the same as {}.", when),
                        gained if gained > 0 => {
                            tf!("{} more than {}.", format_size(gained as u64), when)
                        }
                        lost => tf!("{} less than {}.", format_size(lost.unsigned_abs()), when),
                    });
                }
            }
        }
        let comparing = earlier.is_some();
        let scan_row = div()
            .h(scaled(40.))
            .px(px(12.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .border_b_1()
            .border_color(c(LINE))
            .child(clipped(summary).flex_1().text_color(c(TEXT_2)))
            .when(comparing, |row| {
                row.child(
                    button(
                        "compare-other",
                        if narrow {
                            t("Other scan")
                        } else {
                            t("Compare with another")
                        },
                        ButtonKind::Plain,
                        false,
                    )
                    .h(scaled(26.))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.toggle_compare(true, cx);
                        cx.notify();
                    })),
                )
            })
            .child(
                button(
                    "compare",
                    if comparing {
                        t("Stop comparing")
                    } else {
                        t("Compare")
                    },
                    ButtonKind::Plain,
                    false,
                )
                .h(scaled(26.))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.toggle_compare(false, cx);
                    cx.notify();
                })),
            )
            .when(!comparing, |row| {
                row.child(
                    button("export-scan", t("Export CSV"), ButtonKind::Plain, false)
                        .h(scaled(26.))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.export_scan(cx);
                            cx.notify();
                        })),
                )
                .child(
                    button("save-map", t("Save picture"), ButtonKind::Plain, false)
                        .h(scaled(26.))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.save_map_picture(cx);
                            cx.notify();
                        })),
                )
            })
            .child(
                button("rescan", t("Rescan"), ButtonKind::Plain, false)
                    .h(scaled(26.))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.rescan(cx);
                        cx.notify();
                    })),
            )
            .child(
                button(
                    "scan-other",
                    if narrow {
                        t("New scan")
                    } else {
                        t("Scan something else")
                    },
                    ButtonKind::Plain,
                    false,
                )
                .h(scaled(26.))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.close_scan();
                    cx.notify();
                })),
            );

        let bottom_height = if short { 172. } else { 268. };

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(live.unwrap_or(scan_row))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.render_tree(&scan, narrow, roomy, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(self.render_legend(cx))
                            .children(self.render_zoom_path(&scan, cx))
                            .child(if nothing {
                                div()
                                    .flex_1()
                                    .min_h(px(100.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(c(TEXT_3))
                                    .child(t("No file in this scan passes the filter."))
                                    .into_any_element()
                            } else {
                                self.render_treemap(&scan, cx).into_any_element()
                            })
                            .child(self.render_readout(&scan, tight(width)))
                            .child(
                                div()
                                    .h(px(bottom_height))
                                    .flex()
                                    .flex_none()
                                    .border_t_1()
                                    .border_color(c(LINE))
                                    .child(self.render_file_types(&scan, tight(width), cx))
                                    .child(self.render_files(&scan, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_tree(
        &self,
        scan: &Arc<Scan>,
        narrow: bool,
        roomy: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let comparing = self.compared_with().is_some();
        let header = div()
            .h(scaled(28.))
            .pl(px(12.))
            .pr(px(14.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .border_b_1()
            .border_color(c(LINE))
            .text_size(scaled(12.))
            .line_height(scaled(16.))
            .text_color(c(TEXT_3))
            .child(div().flex_1().child(t("Name")))
            .child(column_label(
                if comparing {
                    tc!("Change", "a column")
                } else {
                    t("Of parent")
                },
                86.,
            ))
            .child(column_label(t("Size"), 64.))
            .when(roomy, |header| {
                header.child(column_label(t("On disk"), 64.))
            })
            .when(!narrow, |header| {
                header.child(column_label(t("Files"), 64.))
            });

        let scan = scan.clone();
        let list = uniform_list(
            "disk-tree",
            self.rows.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|position| {
                        let (node, depth) = this.rows[position];
                        let info = scan.node(node);
                        let at_cursor = position == this.disk_cursor;
                        let on_bone = at_cursor && this.disk.pane == Pane::Tree;
                        let marked = this.marked_nodes.contains(&node);
                        let expanded = this.expanded.contains(&node);
                        let parent_size = scan
                            .parent_of(node)
                            .map_or(info.size, |parent| scan.node(parent).size);
                        let share = if parent_size > 0 {
                            info.size as f32 / parent_size as f32
                        } else {
                            0.
                        };
                        let text = if on_bone { ON_BONE } else { TEXT };
                        let secondary = if on_bone { ON_BONE_2 } else { TEXT_2 };
                        let danger = if on_bone { DANGER_ON_BONE } else { DANGER };
                        let fill = if info.is_dir {
                            if on_bone { ON_BONE_2 } else { FOLDER_METER }
                        } else {
                            info.category.color()
                        };
                        let has_children = info.is_dir && !info.children.is_empty();

                        list_item(
                            div()
                                .id(("tree-row", position))
                                .h(px(tree_row_h()))
                                .mx(px(4.))
                                .pl(px(4. + 14. * depth as f32))
                                .pr(px(10.))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .rounded(px(3.))
                                .when(on_bone, |row| row.bg(c(BONE)))
                                .when(at_cursor && !on_bone, |row| row.bg(c(RAISED)))
                                .cursor_pointer()
                                .when(!at_cursor, |row| row.hover(|style| style.bg(c(HOVER))))
                                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                    this.disk.pane = Pane::Tree;
                                    this.set_disk_cursor(position);
                                    if event.click_count() >= 2 {
                                        if has_children {
                                            this.toggle_expanded(node);
                                        } else {
                                            this.show_node_in_browse(node);
                                        }
                                    }
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .id(("twist", position))
                                        .size(scaled(14.))
                                        .flex_none()
                                        .when(has_children, |twist| {
                                            twist
                                                .cursor_pointer()
                                                .on_click(cx.listener(
                                                    move |this, _: &ClickEvent, _, cx| {
                                                        cx.stop_propagation();
                                                        this.toggle_expanded(node);
                                                        cx.notify();
                                                    },
                                                ))
                                                .child(icon(
                                                    if expanded {
                                                        "icons/chevron-down.svg"
                                                    } else {
                                                        "icons/chevron-right.svg"
                                                    },
                                                    14.,
                                                    secondary,
                                                ))
                                        }),
                                )
                                .child(icon(
                                    if info.is_dir {
                                        if expanded {
                                            "icons/folder-open.svg"
                                        } else {
                                            "icons/folder.svg"
                                        }
                                    } else {
                                        info.category.icon()
                                    },
                                    14.,
                                    if on_bone {
                                        ON_BONE
                                    } else if info.is_dir {
                                        TEXT_2
                                    } else {
                                        info.category.color()
                                    },
                                ))
                                .child(
                                    clipped(if node == scan::ROOT {
                                        root_label(&scan)
                                    } else {
                                        info.name.to_string()
                                    })
                                    .flex_1()
                                    .text_color(c(text)),
                                )
                                .when(marked, |row| {
                                    row.child(icon("icons/trash-2.svg", 12., danger))
                                })
                                .when(comparing, |row| {
                                    let was = this
                                        .changes()
                                        .map(|sizes| sizes.get(node as usize).copied().flatten());
                                    let grew =
                                        was.is_some_and(|was| disk::growth(info.size, was) > 0);
                                    row.child(small_cell(
                                        was.map_or_else(String::new, |was| {
                                            disk::change_label(info.size, was)
                                        }),
                                        86.,
                                        if grew { text } else { secondary },
                                    ))
                                })
                                .when(!comparing, |row| {
                                    row.child(meter(
                                        share,
                                        40.,
                                        4.,
                                        fill,
                                        if on_bone {
                                            METER_TRACK_ON_BONE
                                        } else {
                                            METER_TRACK
                                        },
                                    ))
                                    .child(small_cell(
                                        if share >= 0.9995 {
                                            "100%".to_string()
                                        } else {
                                            format!("{:.1}%", share * 100.)
                                        },
                                        40.,
                                        secondary,
                                    ))
                                })
                                .child(small_cell(
                                    if info.linked {
                                        "link".to_string()
                                    } else {
                                        format_size(info.size)
                                    },
                                    64.,
                                    if marked { danger } else { secondary },
                                ))
                                .when(roomy, |row| {
                                    row.child(small_cell(
                                        if info.linked {
                                            String::new()
                                        } else {
                                            format_size(info.allocated)
                                        },
                                        64.,
                                        secondary,
                                    ))
                                })
                                .when(!narrow, |row| {
                                    row.child(small_cell(
                                        if info.is_dir {
                                            format_count(info.files)
                                        } else {
                                            String::new()
                                        },
                                        64.,
                                        secondary,
                                    ))
                                }),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.tree_scroll)
        .flex_1()
        .min_h_0();

        div()
            .w(scaled(if narrow {
                340.
            } else if roomy {
                590.
            } else {
                520.
            }))
            .h_full()
            .flex()
            .flex_none()
            .flex_col()
            .border_r_1()
            .border_color(c(LINE))
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .py(px(4.))
                    .flex()
                    .flex_col()
                    .child(list),
            )
    }

    fn tile_at(&self, position: Point<Pixels>) -> Option<u32> {
        let cache = self.tiles.borrow();
        let x = f32::from(position.x) - cache.origin.0;
        let y = f32::from(position.y) - cache.origin.1;
        treemap::hit(&cache.tiles, x, y).map(|tile| tile.node)
    }

    fn render_treemap(&self, scan: &Arc<Scan>, cx: &mut Context<Self>) -> impl IntoElement {
        let scan = scan.clone();
        let cache = self.tiles.clone();
        let generation = self.scan_generation.wrapping_add(self.disk.revision);
        let zoom = self.zoom_node(&scan);
        let free = self.map_free(&scan);
        let cursor = self.focus_node();
        let hover = self.hover_node;
        let marked = self.marked_nodes.clone();

        div()
            .id("treemap")
            .flex_1()
            .min_h(px(100.))
            .mx(px(12.))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let node = this.tile_at(event.position);
                if node != this.hover_node {
                    this.hover_node = node;
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !hovered && this.hover_node.is_some() {
                    this.hover_node = None;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    let Some(node) = this.tile_at(event.position) else {
                        return;
                    };
                    if node == FREE_SPACE {
                        return;
                    }
                    this.disk.pane = Pane::Tree;
                    this.reveal_node(node);
                    if event.click_count >= 2 {
                        this.show_node_in_browse(node);
                    }
                    cx.notify();
                }),
            )
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                let turned = f32::from(event.delta.pixel_delta(px(20.)).y);
                if turned != 0. {
                    this.wheel_zoom(turned > 0., this.tile_at(event.position));
                    cx.notify();
                }
            }))
            .child(
                canvas(
                    {
                        let scan = scan.clone();
                        move |bounds: Bounds<Pixels>, _: &mut Window, _: &mut App| {
                            let width = f32::from(bounds.size.width).max(0.);
                            let height = f32::from(bounds.size.height).max(0.);
                            let key = (width as u32, height as u32, generation);
                            let mut cache = cache.borrow_mut();
                            if cache.key != key || cache.tiles.is_empty() {
                                let area = Rect {
                                    x: 0.,
                                    y: 0.,
                                    w: width,
                                    h: height,
                                };
                                *cache = TileCache {
                                    key,
                                    tiles: Rc::new(treemap::layout(
                                        &scan,
                                        zoom,
                                        area,
                                        free,
                                        text_scale(),
                                    )),
                                    origin: cache.origin,
                                };
                            }
                            cache.origin = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                            cache.tiles.clone()
                        }
                    },
                    move |bounds, tiles: Rc<Vec<Tile>>, window, cx| {
                        paint_treemap(
                            &scan,
                            &tiles,
                            bounds,
                            Highlights {
                                cursor,
                                hover,
                                marked: &marked,
                                free,
                            },
                            window,
                            cx,
                        );
                    },
                )
                .size_full(),
            )
    }

    fn render_legend(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let filter = self.disk.filter.clone();
        let categories = Category::ALL
            .into_iter()
            .enumerate()
            .map(|(index, category)| {
                let only = Query::for_category(category);
                let on = filter == only;
                div()
                    .id(("legend", index))
                    .h(scaled(22.))
                    .px(px(6.))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .rounded(px(3.))
                    .cursor_pointer()
                    .when(on, |entry| entry.bg(c(RAISED)).text_color(c(TEXT)))
                    .hover(|style| style.bg(c(RAISED)).text_color(c(TEXT)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.toggle_scan_filter(only.clone(), cx);
                        cx.notify();
                    }))
                    .child(div().size(px(8.)).rounded(px(2.)).bg(tile_color(category)))
                    .child(category.short_label())
            })
            .collect::<Vec<_>>();
        div()
            .h(scaled(34.))
            .px(px(6.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .text_size(scaled(12.))
            .line_height(scaled(16.))
            .text_color(c(TEXT_2))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .overflow_hidden()
                    .children(categories),
            )
            .when(!filter.is_empty(), |legend| {
                legend.child(
                    div()
                        .id("clear-scan-filter")
                        .max_w(scaled(220.))
                        .h(scaled(22.))
                        .pl(px(8.))
                        .pr(px(5.))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(5.))
                        .rounded(px(3.))
                        .bg(c(RAISED))
                        .text_color(c(TEXT))
                        .cursor_pointer()
                        .hover(|style| style.bg(c(RAISED_HOVER)))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.set_scan_filter(String::new(), cx);
                            cx.notify();
                        }))
                        .child(clipped(filter.clone()))
                        .child(icon("icons/x.svg", 12., TEXT_2)),
                )
            })
            .when(
                self.scan_free > 0 && self.disk.filtered.is_none(),
                |legend| {
                    legend.child(
                        div()
                            .id("toggle-free-space")
                            .px(px(8.))
                            .h(scaled(22.))
                            .flex()
                            .flex_none()
                            .items_center()
                            .rounded(px(3.))
                            .cursor_pointer()
                            .hover(|style| style.bg(c(RAISED)).text_color(c(TEXT)))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.show_free = !this.show_free;
                                this.disk.revision += 1;
                                cx.notify();
                            }))
                            .child(if self.show_free {
                                t("Hide free space")
                            } else {
                                t("Show free space")
                            }),
                    )
                },
            )
    }

    /// The way from the scanned folder down to the one the treemap is zoomed
    /// into. There only while it is zoomed.
    fn render_zoom_path(
        &self,
        scan: &Arc<Scan>,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let zoom = self.zoom_node(scan);
        if zoom == scan::ROOT {
            return None;
        }
        let mut crumbs: Vec<(String, u32)> = scan
            .lineage(zoom)
            .into_iter()
            .map(|node| {
                let label = if node == scan::ROOT {
                    root_label(scan)
                } else {
                    scan.node(node).name.to_string()
                };
                (label, node)
            })
            .collect();
        if crumbs.len() > 5 {
            let tail = crumbs.split_off(crumbs.len() - 3);
            let hidden = crumbs.last().map_or(scan::ROOT, |&(_, node)| node);
            crumbs.truncate(1);
            crumbs.push(("\u{2026}".to_string(), hidden));
            crumbs.extend(tail);
        }
        let last = crumbs.len() - 1;
        let crumbs = crumbs
            .into_iter()
            .enumerate()
            .flat_map(|(index, (label, node))| {
                let crumb = div()
                    .id(("zoom-crumb", index))
                    .max_w(scaled(180.))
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
                        this.set_zoom(node);
                        cx.notify();
                    }))
                    .child(clipped(label))
                    .into_any_element();
                let separator = (index != last)
                    .then(|| icon("icons/chevron-right.svg", 12., TEXT_3).into_any_element());
                std::iter::once(crumb).chain(separator)
            })
            .collect::<Vec<_>>();
        Some(
            div()
                .h(scaled(26.))
                .px(px(6.))
                .pb(px(4.))
                .flex()
                .flex_none()
                .items_center()
                .overflow_hidden()
                .text_size(scaled(12.))
                .line_height(scaled(16.))
                .children(crumbs),
        )
    }

    /// What the tile under the pointer or the cursor is. `tight` leaves the
    /// space on disk and the count of files to the tree, so the path has room.
    fn render_readout(&self, scan: &Arc<Scan>, tight: bool) -> impl IntoElement {
        let node = self.hover_node.or(self.focus_node());
        let (path, facts) = match node {
            Some(FREE_SPACE) => (
                t("Free space").to_string(),
                vec![format_size(self.scan_free)],
            ),
            Some(node) => {
                let info = scan.node(node);
                let whole = self.scan.as_ref().map_or(0, |whole| whole.total()) + self.scan_free;
                let share = if whole > 0 {
                    info.size as f64 / whole as f64 * 100.
                } else {
                    0.
                };
                let mut facts = if info.linked {
                    vec![t("Hard link to a file counted under another name").to_string()]
                } else {
                    let mut facts = vec![format_size(info.size)];
                    if !tight {
                        facts.push(tf!("{} on disk", format_size(info.allocated)));
                    }
                    facts.push(tf!("{}% of the whole", format!("{share:.1}")));
                    facts
                };
                if info.is_dir && !tight {
                    facts.push(files::plural(info.files, "file", "files"));
                }
                if let Some(sizes) = self.changes() {
                    let was = sizes.get(node as usize).copied().flatten();
                    match (was, disk::growth(info.size, was)) {
                        (None, _) => facts.push(t("new").to_string()),
                        (_, 0) => {}
                        (_, gained) if gained > 0 => {
                            facts.push(tf!("{} more", format_size(gained as u64)))
                        }
                        (_, lost) => facts.push(tf!("{} less", format_size(lost.unsigned_abs()))),
                    }
                }
                (scan.path_of(node).display().to_string(), facts)
            }
            None => (String::new(), Vec::new()),
        };
        div()
            .h(scaled(30.))
            .px(px(12.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(16.))
            .text_size(scaled(12.))
            .line_height(scaled(16.))
            .text_color(c(TEXT_2))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_start()
                    .text_color(c(TEXT))
                    .child(path),
            )
            .children(facts.into_iter().map(|fact| div().flex_none().child(fact)))
    }

    /// `tight` leaves a row its name and its size: the meter and the count
    /// of files would take the room of the name.
    fn render_file_types(
        &self,
        scan: &Arc<Scan>,
        tight: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let total = scan.total().max(1);
        let scan = scan.clone();
        let by_age = self.disk.by_age;
        let ages = self.disk.ages.clone();
        let count = if by_age {
            ages.len()
        } else {
            scan.extensions.len()
        };
        let choice = |id: &'static str, label: &'static str, ages: bool| {
            let on = by_age == ages;
            div()
                .id(id)
                .h(scaled(22.))
                .px(px(6.))
                .flex()
                .items_center()
                .rounded(px(3.))
                .cursor_pointer()
                .text_color(c(if on { TEXT } else { TEXT_3 }))
                .when(!on, |choice| {
                    choice.hover(|style| style.bg(c(RAISED)).text_color(c(TEXT)))
                })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.show_ages(ages);
                    cx.notify();
                }))
                .child(label)
        };
        let title = div()
            .px(px(6.))
            .h(scaled(32.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(choice("show-types", t("File types"), false))
            .child(choice("show-ages", t("Last changed"), true));
        div()
            .w(gpui::relative(0.5))
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(c(LINE))
            .child(title)
            .child(
                uniform_list(
                    "file-types",
                    count,
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|index| {
                                let on_bone = this.disk.pane == Pane::Types
                                    && index == this.disk.types_cursor;
                                let (label, bytes, files, color, only) = if by_age {
                                    let band = &ages[index];
                                    (
                                        crate::lang::t(band.label).to_string(),
                                        band.bytes,
                                        band.files,
                                        None,
                                        band.filter.to_string(),
                                    )
                                } else {
                                    let stat = &scan.extensions[index];
                                    (
                                        if stat.extension.is_empty() {
                                            t("No extension").to_string()
                                        } else {
                                            format!(".{}", stat.extension)
                                        },
                                        stat.bytes,
                                        stat.files,
                                        Some(stat.category.color()),
                                        Query::for_extension(&stat.extension),
                                    )
                                };
                                list_item(
                                    div()
                                        .id(("file-type", index))
                                        .h(scaled(24.))
                                        .mx(px(4.))
                                        .px(px(8.))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .rounded(px(3.))
                                        .cursor_pointer()
                                        .when(on_bone, |row| row.bg(c(BONE)).text_color(c(ON_BONE)))
                                        .when(!on_bone, |row| row.hover(|style| style.bg(c(HOVER))))
                                        .on_click(cx.listener(
                                            move |this, _: &ClickEvent, _, cx| {
                                                this.set_pane_cursor(Pane::Types, index);
                                                this.toggle_scan_filter(only.clone(), cx);
                                                cx.notify();
                                            },
                                        ))
                                        .children(color.map(|color| {
                                            div()
                                                .size(px(8.))
                                                .flex_none()
                                                .rounded(px(2.))
                                                .bg(c(color))
                                        }))
                                        .child(clipped(label).flex_1())
                                        .when(!tight, |row| {
                                            row.child(meter(
                                                bytes as f32 / total as f32,
                                                56.,
                                                4.,
                                                if on_bone {
                                                    ON_BONE_2
                                                } else {
                                                    color.unwrap_or(FOLDER_METER)
                                                },
                                                if on_bone {
                                                    METER_TRACK_ON_BONE
                                                } else {
                                                    METER_TRACK
                                                },
                                            ))
                                        })
                                        .child(small_cell(
                                            format_size(bytes),
                                            64.,
                                            if on_bone { ON_BONE_2 } else { TEXT_2 },
                                        ))
                                        .when(!tight, |row| {
                                            row.child(small_cell(
                                                format_count(files),
                                                64.,
                                                if on_bone { ON_BONE_2 } else { TEXT_3 },
                                            ))
                                        }),
                                )
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.disk.types_scroll)
                .flex_1()
                .min_h_0(),
            )
    }

    fn render_files(&self, scan: &Arc<Scan>, cx: &mut Context<Self>) -> impl IntoElement {
        let scan = scan.clone();
        let all = scan.largest.len();
        let count = all.min(FILES_SHOWN);
        div()
            .w(gpui::relative(0.5))
            .h_full()
            .flex()
            .flex_col()
            .child(panel_title(t("Files by size")).when(all > count, |title| {
                title.child(
                    div()
                        .flex_1()
                        .flex()
                        .justify_end()
                        .font_weight(FontWeight::NORMAL)
                        .text_size(scaled(12.))
                        .text_color(c(TEXT_3))
                        .child(tf!(
                            "The largest {} of {}",
                            format_count(count as u64),
                            format_count(all as u64)
                        )),
                )
            }))
            .child(
                uniform_list(
                    "files-by-size",
                    count,
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|index| {
                                let node = scan.largest[index];
                                let info = scan.node(node);
                                let marked = this.marked_nodes.contains(&node);
                                let on_bone = this.disk.pane == Pane::Files
                                    && index == this.disk.files_cursor;
                                let danger = if on_bone { DANGER_ON_BONE } else { DANGER };
                                let folder = scan
                                    .parent_of(node)
                                    .map(|parent| relative_label(&scan, parent))
                                    .unwrap_or_default();
                                list_item(
                                    div()
                                        .id(("file-by-size", index))
                                        .h(scaled(36.))
                                        .mx(px(4.))
                                        .px(px(8.))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .rounded(px(3.))
                                        .when(on_bone, |row| row.bg(c(BONE)).text_color(c(ON_BONE)))
                                        .cursor_pointer()
                                        .when(!on_bone, |row| row.hover(|style| style.bg(c(HOVER))))
                                        .on_click(cx.listener(
                                            move |this, event: &ClickEvent, _, cx| {
                                                this.reveal_node(node);
                                                this.set_pane_cursor(Pane::Files, index);
                                                if event.click_count() >= 2 {
                                                    this.show_node_in_browse(node);
                                                }
                                                cx.notify();
                                            },
                                        ))
                                        .child(icon(
                                            info.category.icon(),
                                            14.,
                                            if on_bone {
                                                ON_BONE
                                            } else {
                                                info.category.color()
                                            },
                                        ))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_col()
                                                .child(
                                                    clipped(info.name.to_string())
                                                        .line_height(scaled(16.)),
                                                )
                                                .child(
                                                    clipped(folder)
                                                        .text_size(scaled(11.))
                                                        .line_height(scaled(14.))
                                                        .text_color(c(if on_bone {
                                                            ON_BONE_2
                                                        } else {
                                                            TEXT_3
                                                        })),
                                                ),
                                        )
                                        .when(marked, |row| {
                                            row.child(icon("icons/trash-2.svg", 12., danger))
                                        })
                                        .child(small_cell(
                                            if info.linked {
                                                "link".to_string()
                                            } else {
                                                format_size(info.size)
                                            },
                                            64.,
                                            if marked {
                                                danger
                                            } else if on_bone {
                                                ON_BONE_2
                                            } else {
                                                TEXT_2
                                            },
                                        )),
                                )
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.disk.files_scroll)
                .flex_1()
                .min_h_0(),
            )
    }

    /// The line above the tree while it shows what a running scan has found.
    fn live_row(&self, scanning: &crate::app::Scanning, cx: &mut Context<Self>) -> gpui::Div {
        let bytes = scanning.progress.bytes.load(Ordering::Relaxed);
        let fraction = scanning
            .expected
            .filter(|&expected| expected > 0)
            .map(|expected| (bytes as f32 / expected as f32).min(1.));
        let place = files::place_name(&scanning.root);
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
                clipped(tf!("Scanning {}. {}.", place, found_so_far(scanning)))
                    .flex_1()
                    .text_color(c(TEXT_2)),
            )
            .when_some(fraction, |row, fraction| {
                row.child(meter(fraction, 160., 4., BONE, METER_TRACK))
            })
            .child(
                button("stop-scan", t("Stop"), ButtonKind::Plain, false)
                    .h(scaled(26.))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.stop_scan();
                        cx.notify();
                    })),
            )
    }

    fn render_scanning(
        &self,
        scanning: &crate::app::Scanning,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let bytes = scanning.progress.bytes.load(Ordering::Relaxed);
        let current = scanning
            .progress
            .current
            .lock()
            .map(|path| path.clone())
            .unwrap_or_default();
        let fraction = scanning
            .expected
            .filter(|&expected| expected > 0)
            .map(|expected| (bytes as f32 / expected as f32).min(1.));

        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(14.))
            .child(
                div()
                    .text_size(scaled(18.))
                    .line_height(scaled(24.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if scanning.root.as_os_str().is_empty() {
                        t("Scanning all drives").to_string()
                    } else {
                        tf!("Scanning {}", scanning.root.display())
                    }),
            )
            .child(div().text_color(c(TEXT_2)).child(found_so_far(scanning)))
            .when_some(fraction, |view, fraction| {
                view.child(meter(fraction, 320., 4., BONE, METER_TRACK))
            })
            .child(
                div()
                    .w(scaled(560.))
                    .flex()
                    .justify_center()
                    .font_family(MONO_FONT)
                    .text_size(scaled(12.))
                    .text_color(c(TEXT_3))
                    .child(clipped(current)),
            )
            .child(
                button("stop-scan", t("Stop"), ButtonKind::Plain, false).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        this.stop_scan();
                        cx.notify();
                    },
                )),
            )
    }

    fn render_scan_chooser(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let system_drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        let drives = self.drives.iter().enumerate().map(|(index, drive)| {
            let root = drive.root.clone();
            let fast_root = drive.root.clone();
            let is_system = system_drive.starts_with(drive.letter);
            let fraction = if drive.total > 0 {
                drive.used() as f32 / drive.total as f32
            } else {
                0.
            };
            div()
                .h(scaled(56.))
                .px(px(14.))
                .flex()
                .items_center()
                .gap(px(12.))
                .when(index > 0, |row| row.border_t_1().border_color(c(LINE)))
                .child(icon(
                    if drive.removable {
                        "icons/usb.svg"
                    } else {
                        "icons/hard-drive.svg"
                    },
                    16.,
                    TEXT_2,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(clipped(drive.display_name()))
                        .child(
                            clipped(tf!(
                                "{}, {} used of {}",
                                drive.file_system,
                                format_size(drive.used()),
                                format_size(drive.total)
                            ))
                            .text_size(scaled(12.))
                            .line_height(scaled(16.))
                            .text_color(c(TEXT_2)),
                        ),
                )
                .child(meter(fraction, 120., 4., FOLDER_METER, METER_TRACK))
                .when(drive.has_file_table, |row| {
                    row.child(
                        div()
                            .id(("fast-scan-drive", index))
                            .child(button(
                                "fast-scan",
                                t("Fast scan"),
                                ButtonKind::Plain,
                                false,
                            ))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.start_fast_scan(fast_root.clone(), cx);
                                cx.notify();
                            })),
                    )
                })
                .child(
                    div()
                        .id(("scan-drive", index))
                        .child(button(
                            "scan",
                            t("Scan"),
                            if is_system {
                                ButtonKind::Primary
                            } else {
                                ButtonKind::Plain
                            },
                            false,
                        ))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.start_scan(root.clone(), cx);
                            cx.notify();
                        })),
                )
        });

        let folder = self.tab().dir.clone();
        let folder_text = folder.display().to_string();
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(scaled(560.))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(scaled(18.))
                                    .line_height(scaled(24.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(t("Choose a drive to scan")),
                            )
                            .when(self.drives.len() > 1, |row| {
                                row.child(
                                    button(
                                        "scan-all",
                                        t("Scan every drive"),
                                        ButtonKind::Plain,
                                        false,
                                    )
                                    .on_click(cx.listener(
                                        |this, _: &ClickEvent, _, cx| {
                                            this.start_scan(std::path::PathBuf::new(), cx);
                                            cx.notify();
                                        },
                                    )),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(c(LINE_2))
                            .children(drives),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(
                                button(
                                    "scan-folder",
                                    t("Scan the open folder"),
                                    ButtonKind::Plain,
                                    false,
                                )
                                .on_click(cx.listener(
                                    move |this, _: &ClickEvent, _, cx| {
                                        this.start_scan(folder.clone(), cx);
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis_start()
                                    .text_size(scaled(12.))
                                    .text_color(c(TEXT_3))
                                    .child(folder_text),
                            )
                            .child(
                                button(
                                    "open-scan",
                                    t("Open a saved scan"),
                                    ButtonKind::Plain,
                                    false,
                                )
                                .on_click(cx.listener(
                                    |this, _: &ClickEvent, _, cx| {
                                        this.open_saved_scan(cx);
                                        cx.notify();
                                    },
                                )),
                            ),
                    ),
            )
    }
}

/// The scanned folder's own name, or the drive.
fn root_label(scan: &Scan) -> String {
    if scan.covers_several() {
        return scan::SEVERAL.into();
    }
    match scan.root.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => scan.root.display().to_string(),
    }
}

/// Where a node is, counted from the scanned folder.
fn relative_label(scan: &Scan, node: u32) -> String {
    let path = scan.path_of(node);
    match path.strip_prefix(&scan.root) {
        Ok(rest) if !rest.as_os_str().is_empty() => rest.display().to_string(),
        _ => root_label(scan),
    }
}

struct Highlights<'a> {
    cursor: Option<u32>,
    hover: Option<u32>,
    marked: &'a std::collections::HashSet<u32>,
    free: u64,
}

fn snap(rect: Rect, origin: Point<Pixels>) -> Bounds<Pixels> {
    let x0 = (f32::from(origin.x) + rect.x).round();
    let y0 = (f32::from(origin.y) + rect.y).round();
    let x1 = (f32::from(origin.x) + rect.x + rect.w).round();
    let y1 = (f32::from(origin.y) + rect.y + rect.h).round();
    Bounds::new(point(px(x0), px(y0)), size(px(x1 - x0), px(y1 - y0)))
}

fn inset(bounds: Bounds<Pixels>, amount: f32) -> Bounds<Pixels> {
    Bounds::new(
        point(bounds.origin.x + px(amount), bounds.origin.y + px(amount)),
        size(
            (bounds.size.width - px(2. * amount)).max(px(0.)),
            (bounds.size.height - px(2. * amount)).max(px(0.)),
        ),
    )
}

#[allow(clippy::too_many_arguments)]
fn paint_label(
    text: &str,
    x: Pixels,
    y: Pixels,
    max_width: f32,
    font_size: f32,
    weight: FontWeight,
    color: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    if max_width < font_size * 2. || text.is_empty() {
        return;
    }
    let mut label_font = font(UI_FONT);
    label_font.weight = weight;
    let shape = |text: String, window: &Window| {
        let run = TextRun {
            len: text.len(),
            font: label_font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window
            .text_system()
            .shape_line(text.into(), px(font_size), &[run], None)
    };
    let mut line = shape(text.to_string(), window);
    if f32::from(line.width()) > max_width {
        let mut cut = line
            .closest_index_for_x(px(max_width - font_size * 0.8))
            .min(text.len());
        while cut > 0 && !text.is_char_boundary(cut) {
            cut -= 1;
        }
        if cut == 0 {
            return;
        }
        line = shape(format!("{}\u{2026}", &text[..cut]), window);
    }
    let _ = line.paint(
        point(x, y),
        px(font_size + 2.),
        TextAlign::Left,
        None,
        window,
        cx,
    );
}

fn paint_hatch(bounds: Bounds<Pixels>, window: &mut Window) {
    let x0 = f32::from(bounds.origin.x);
    let y0 = f32::from(bounds.origin.y);
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        let mut offset = -height;
        while offset < width {
            let mut builder = PathBuilder::stroke(px(2.));
            builder.move_to(point(px(x0 + offset), px(y0 + height)));
            builder.line_to(point(px(x0 + offset + height), px(y0)));
            if let Ok(path) = builder.build() {
                window.paint_path(path, hatch());
            }
            offset += 6.;
        }
    });
}

fn paint_treemap(
    scan: &Scan,
    tiles: &[Tile],
    bounds: Bounds<Pixels>,
    highlights: Highlights,
    window: &mut Window,
    cx: &mut App,
) {
    let origin = bounds.origin;
    // The names are text, and so is what decides whether one fits.
    let text = text_scale();
    let small = 11. * text;
    window.paint_quad(fill(bounds, c(HOLD)));
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        for tile in tiles {
            let rect = snap(tile.rect, origin);
            let width = f32::from(rect.size.width);
            let height = f32::from(rect.size.height);
            match tile.kind {
                TileKind::Group { depth, header } => {
                    window.paint_quad(fill(rect, c(if depth <= 1 { GROUP_1 } else { GROUP_2 })));
                    if header {
                        let info = scan.node(tile.node);
                        let label = format!("{}  {}", info.name, format_size(info.size));
                        paint_label(
                            &label,
                            rect.origin.x + px(4.),
                            rect.origin.y + px(1.),
                            width - 8.,
                            small,
                            FontWeight::NORMAL,
                            c(TEXT_2),
                            window,
                            cx,
                        );
                    }
                }
                TileKind::Leaf if tile.node == FREE_SPACE => {
                    window.paint_quad(quad(
                        rect,
                        px(0.),
                        c(HOLD),
                        px(1.),
                        c(LINE_2),
                        gpui::BorderStyle::default(),
                    ));
                    if width >= 58. * text && height >= 34. * text {
                        paint_label(
                            t("Free space"),
                            rect.origin.x + px(5.),
                            rect.origin.y + px(3.),
                            width - 10.,
                            small,
                            FontWeight::SEMIBOLD,
                            c(TEXT_2),
                            window,
                            cx,
                        );
                        paint_label(
                            &format_size(highlights.free),
                            rect.origin.x + px(5.),
                            rect.origin.y + px(3. + 13. * text),
                            width - 10.,
                            small,
                            FontWeight::NORMAL,
                            c(TEXT_2),
                            window,
                            cx,
                        );
                    }
                }
                TileKind::Rest => {
                    let face = Bounds::new(
                        rect.origin,
                        size(rect.size.width - px(1.), rect.size.height - px(1.)),
                    );
                    let mut color = tile_color(scan.node(tile.node).category);
                    color.a = 0.55;
                    window.paint_quad(fill(face, color));
                }
                TileKind::Leaf => {
                    if width < 2. || height < 2. {
                        continue;
                    }
                    let info = scan.node(tile.node);
                    let face = Bounds::new(
                        rect.origin,
                        size(rect.size.width - px(1.), rect.size.height - px(1.)),
                    );
                    window.paint_quad(fill(face, tile_color(info.category)));
                    let marked = highlights.marked.contains(&tile.node);
                    if marked {
                        paint_hatch(face, window);
                    }
                    if width >= 58. * text && height >= 17. * text {
                        if marked {
                            // The label sits on a patch of the tile's own
                            // colour so the hatching does not cross it.
                            let chip = Bounds::new(
                                rect.origin,
                                size(
                                    px((width - 1.)
                                        .min(info.name.chars().count() as f32 * 6.6 * text + 10.)),
                                    scaled(if height >= 30. * text { 30. } else { 16. }),
                                ),
                            );
                            window.paint_quad(fill(chip, tile_color(info.category)));
                        }
                        paint_label(
                            &info.name,
                            rect.origin.x + px(4.),
                            rect.origin.y + px(2.),
                            width - 9.,
                            small,
                            FontWeight::SEMIBOLD,
                            c(TILE_TEXT),
                            window,
                            cx,
                        );
                        if height >= 30. * text {
                            paint_label(
                                &format_size(info.size),
                                rect.origin.x + px(4.),
                                rect.origin.y + px(2. + 13. * text),
                                width - 9.,
                                small,
                                FontWeight::NORMAL,
                                c(TILE_TEXT),
                                window,
                                cx,
                            );
                        }
                    }
                }
            }
            if tile.node != FREE_SPACE && highlights.marked.contains(&tile.node) {
                if matches!(tile.kind, TileKind::Group { .. }) {
                    paint_hatch(rect, window);
                }
                window.paint_quad(quad(
                    rect,
                    px(0.),
                    gpui::transparent_black(),
                    px(2.),
                    c(DANGER),
                    gpui::BorderStyle::default(),
                ));
            }
        }

        let outline = |node: Option<u32>| {
            node.and_then(|node| tiles.iter().find(|tile| tile.node == node))
                .map(|tile| snap(tile.rect, origin))
        };
        if let Some(rect) = outline(
            highlights
                .hover
                .filter(|&node| Some(node) != highlights.cursor),
        ) {
            window.paint_quad(quad(
                rect,
                px(0.),
                gpui::transparent_black(),
                px(1.),
                tile_hover(),
                gpui::BorderStyle::default(),
            ));
        }
        if let Some(rect) = outline(highlights.cursor) {
            window.paint_quad(quad(
                rect,
                px(0.),
                gpui::transparent_black(),
                px(2.),
                c(TILE_CURSOR),
                gpui::BorderStyle::default(),
            ));
            window.paint_quad(quad(
                inset(rect, 2.),
                px(0.),
                gpui::transparent_black(),
                px(1.),
                c(TILE_TEXT),
                gpui::BorderStyle::default(),
            ));
        }
    });
}
