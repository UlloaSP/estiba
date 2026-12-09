//! Disk usage mode: size-sorted tree, treemap, file types, largest files.

use std::{rc::Rc, sync::atomic::Ordering};

use chrono::{DateTime, Local};
use gpui::{
    AnyElement, App, Bounds, ClickEvent, ContentMask, Context, FontWeight, Hsla,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement,
    PathBuilder, Pixels, Point, SharedString, StatefulInteractiveElement, Styled, TextAlign,
    TextRun, Window, canvas, div, fill, font, point, prelude::FluentBuilder, px, quad, rgba, size,
    uniform_list,
};

use crate::{
    app::{Estiba, TileCache},
    files::{self, format_count, format_size},
    scan::{self, Scan},
    theme::*,
    treemap::{self, FREE_SPACE, Rect, Tile, TileKind},
    ui::{ButtonKind, button, clipped, icon, list_item, meter},
};

fn panel_title(label: &'static str) -> gpui::Div {
    div()
        .px(px(12.))
        .h(px(32.))
        .flex()
        .flex_none()
        .items_center()
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

fn column_label(label: &'static str, width: f32) -> gpui::Div {
    div()
        .w(px(width))
        .flex_none()
        .flex()
        .justify_end()
        .child(label)
}

fn small_cell(text: impl Into<SharedString>, width: f32, color: u32) -> gpui::Div {
    div()
        .w(px(width))
        .flex_none()
        .flex()
        .justify_end()
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(c(color))
        .child(text.into())
}

impl Estiba {
    pub fn render_disk(&self, narrow: bool, short: bool, cx: &mut Context<Self>) -> AnyElement {
        if let Some(scanning) = &self.scanning {
            return self.render_scanning(scanning, cx).into_any_element();
        }
        let Some(scan) = self.scan.clone() else {
            return self.render_scan_chooser(cx).into_any_element();
        };

        let finished = DateTime::<Local>::from(scan.finished).format("%H:%M");
        let place = match scan.root.file_name() {
            Some(name) => name.to_string_lossy().into_owned(),
            None => scan.root.display().to_string(),
        };
        let mut summary = format!("{} in {place}", format_size(scan.total()));
        if self.scan_free > 0 {
            summary.push_str(&format!(", {} free", format_size(self.scan_free)));
        }
        summary.push_str(&format!(
            ". Scanned at {finished} in {:.1} s.",
            scan.elapsed.as_secs_f32()
        ));
        if scan.unreadable > 0 {
            summary.push_str(&format!(
                " {} could not be opened.",
                files::plural(scan.unreadable, "folder", "folders")
            ));
        }
        let root = scan.root.clone();
        let scan_row = div()
            .h(px(40.))
            .px(px(12.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .border_b_1()
            .border_color(c(LINE))
            .child(clipped(summary).flex_1().text_color(c(TEXT_2)))
            .child(
                button("rescan", "Rescan", ButtonKind::Plain, false)
                    .h(px(26.))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.start_scan(root.clone(), cx);
                        cx.notify();
                    })),
            )
            .child(
                button(
                    "scan-other",
                    "Scan something else",
                    ButtonKind::Plain,
                    false,
                )
                .h(px(26.))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.scan = None;
                    this.rows.clear();
                    this.scan_generation += 1;
                    this.rebuild_mark_index();
                    cx.notify();
                })),
            );

        let bottom_height = if short { 172. } else { 268. };

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(scan_row)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.render_tree(&scan, narrow, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(self.render_legend(cx))
                            .child(self.render_treemap(&scan, cx))
                            .child(self.render_readout(&scan))
                            .child(
                                div()
                                    .h(px(bottom_height))
                                    .flex()
                                    .flex_none()
                                    .border_t_1()
                                    .border_color(c(LINE))
                                    .child(self.render_file_types(&scan))
                                    .child(self.render_largest(&scan, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_tree(
        &self,
        scan: &Rc<Scan>,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let header = div()
            .h(px(28.))
            .pl(px(12.))
            .pr(px(14.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .border_b_1()
            .border_color(c(LINE))
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(c(TEXT_3))
            .child(div().flex_1().child("Name"))
            .child(column_label("Of parent", 86.))
            .child(column_label("Size", 64.))
            .when(!narrow, |header| header.child(column_label("Files", 64.)));

        let scan = scan.clone();
        let list = uniform_list(
            "disk-tree",
            self.rows.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|position| {
                        let (node, depth) = this.rows[position];
                        let info = scan.node(node);
                        let on_bone = position == this.disk_cursor;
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
                                .h(px(TREE_ROW_H))
                                .mx(px(4.))
                                .pl(px(4. + 14. * depth as f32))
                                .pr(px(10.))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .rounded(px(3.))
                                .when(on_bone, |row| row.bg(c(BONE)))
                                .when(!on_bone, |row| row.hover(|style| style.bg(c(HOVER))))
                                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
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
                                        .size(px(14.))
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
                                .child(meter(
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
                                .child(small_cell(
                                    format_size(info.size),
                                    64.,
                                    if marked { danger } else { secondary },
                                ))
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
            .w(px(if narrow { 340. } else { 520. }))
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

    fn render_treemap(&self, scan: &Rc<Scan>, cx: &mut Context<Self>) -> impl IntoElement {
        let scan = scan.clone();
        let cache = self.tiles.clone();
        let generation = self.scan_generation;
        let free = if self.show_free { self.scan_free } else { 0 };
        let cursor = self.disk_node();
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
                    this.reveal_node(node);
                    if event.click_count >= 2 {
                        this.show_node_in_browse(node);
                    }
                    cx.notify();
                }),
            )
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
                                    tiles: Rc::new(treemap::layout(&scan, scan::ROOT, area, free)),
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
        let categories = Category::ALL.into_iter().map(|category| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .child(div().size(px(8.)).rounded(px(2.)).bg(c(category.color())))
                .child(category.short_label())
        });
        div()
            .h(px(34.))
            .px(px(12.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(14.))
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(c(TEXT_2))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .overflow_hidden()
                    .children(categories),
            )
            .when(self.scan_free > 0, |legend| {
                legend.child(
                    div()
                        .id("toggle-free-space")
                        .px(px(8.))
                        .h(px(22.))
                        .flex()
                        .flex_none()
                        .items_center()
                        .rounded(px(3.))
                        .cursor_pointer()
                        .hover(|style| style.bg(c(RAISED)).text_color(c(TEXT)))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.show_free = !this.show_free;
                            this.scan_generation += 1;
                            cx.notify();
                        }))
                        .child(if self.show_free {
                            "Hide free space"
                        } else {
                            "Show free space"
                        }),
                )
            })
    }

    fn render_readout(&self, scan: &Rc<Scan>) -> impl IntoElement {
        let node = self.hover_node.or(self.disk_node());
        let (path, facts) = match node {
            Some(FREE_SPACE) => ("Free space".to_string(), vec![format_size(self.scan_free)]),
            Some(node) => {
                let info = scan.node(node);
                let whole = scan.total() + self.scan_free;
                let share = if whole > 0 {
                    info.size as f64 / whole as f64 * 100.
                } else {
                    0.
                };
                let mut facts = vec![format_size(info.size), format!("{share:.1}% of the whole")];
                if info.is_dir {
                    facts.push(files::plural(info.files, "file", "files"));
                }
                (scan.path_of(node).display().to_string(), facts)
            }
            None => (String::new(), Vec::new()),
        };
        div()
            .h(px(30.))
            .px(px(12.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(16.))
            .text_size(px(12.))
            .line_height(px(16.))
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

    fn render_file_types(&self, scan: &Rc<Scan>) -> impl IntoElement {
        let total = scan.total().max(1);
        let scan = scan.clone();
        let count = scan.extensions.len().min(500);
        div()
            .w(gpui::relative(0.5))
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(c(LINE))
            .child(panel_title("File types"))
            .child(
                uniform_list("file-types", count, move |range, _, _| {
                    range
                        .map(|index| {
                            let stat = &scan.extensions[index];
                            list_item(
                                div()
                                    .h(px(24.))
                                    .px(px(12.))
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .size(px(8.))
                                            .flex_none()
                                            .rounded(px(2.))
                                            .bg(c(stat.category.color())),
                                    )
                                    .child(
                                        clipped(if stat.extension.is_empty() {
                                            "No extension".to_string()
                                        } else {
                                            format!(".{}", stat.extension)
                                        })
                                        .flex_1(),
                                    )
                                    .child(meter(
                                        stat.bytes as f32 / total as f32,
                                        56.,
                                        4.,
                                        stat.category.color(),
                                        METER_TRACK,
                                    ))
                                    .child(small_cell(format_size(stat.bytes), 64., TEXT_2))
                                    .child(small_cell(format_count(stat.files), 64., TEXT_3)),
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .flex_1()
                .min_h_0(),
            )
    }

    fn render_largest(&self, scan: &Rc<Scan>, cx: &mut Context<Self>) -> impl IntoElement {
        let scan = scan.clone();
        let count = scan.largest.len();
        div()
            .w(gpui::relative(0.5))
            .h_full()
            .flex()
            .flex_col()
            .child(panel_title("Largest files"))
            .child(
                uniform_list(
                    "largest-files",
                    count,
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|index| {
                                let node = scan.largest[index];
                                let info = scan.node(node);
                                let marked = this.marked_nodes.contains(&node);
                                let folder = scan
                                    .parent_of(node)
                                    .map(|parent| relative_label(&scan, parent))
                                    .unwrap_or_default();
                                list_item(
                                    div()
                                        .id(("largest", index))
                                        .h(px(36.))
                                        .mx(px(4.))
                                        .px(px(8.))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .rounded(px(3.))
                                        .hover(|style| style.bg(c(HOVER)))
                                        .on_click(cx.listener(
                                            move |this, event: &ClickEvent, _, cx| {
                                                this.reveal_node(node);
                                                if event.click_count() >= 2 {
                                                    this.show_node_in_browse(node);
                                                }
                                                cx.notify();
                                            },
                                        ))
                                        .child(icon(
                                            info.category.icon(),
                                            14.,
                                            info.category.color(),
                                        ))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_col()
                                                .child(
                                                    clipped(info.name.to_string())
                                                        .line_height(px(16.)),
                                                )
                                                .child(
                                                    clipped(folder)
                                                        .text_size(px(11.))
                                                        .line_height(px(14.))
                                                        .text_color(c(TEXT_3)),
                                                ),
                                        )
                                        .when(marked, |row| {
                                            row.child(icon("icons/trash-2.svg", 12., DANGER))
                                        })
                                        .child(small_cell(
                                            format_size(info.size),
                                            64.,
                                            if marked { DANGER } else { TEXT_2 },
                                        )),
                                )
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1()
                .min_h_0(),
            )
    }

    fn render_scanning(
        &self,
        scanning: &crate::app::Scanning,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let files = scanning.progress.files.load(Ordering::Relaxed);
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
                    .text_size(px(18.))
                    .line_height(px(24.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("Scanning {}", scanning.root.display())),
            )
            .child(div().text_color(c(TEXT_2)).child(match scanning.expected {
                Some(expected) => format!(
                    "{} of {} found in {}",
                    format_size(bytes),
                    format_size(expected),
                    files::plural(files, "file", "files")
                ),
                None => format!(
                    "{} found in {}",
                    format_size(bytes),
                    files::plural(files, "file", "files")
                ),
            }))
            .when_some(fraction, |view, fraction| {
                view.child(meter(fraction, 320., 4., BONE, METER_TRACK))
            })
            .child(
                div()
                    .w(px(560.))
                    .flex()
                    .justify_center()
                    .font_family(MONO_FONT)
                    .text_size(px(12.))
                    .text_color(c(TEXT_3))
                    .child(clipped(current)),
            )
            .child(
                button("stop-scan", "Stop", ButtonKind::Plain, false).on_click(cx.listener(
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
            let is_system = system_drive.starts_with(drive.letter);
            let fraction = if drive.total > 0 {
                drive.used() as f32 / drive.total as f32
            } else {
                0.
            };
            div()
                .h(px(56.))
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
                            clipped(format!(
                                "{}, {} used of {}",
                                drive.file_system,
                                format_size(drive.used()),
                                format_size(drive.total)
                            ))
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(c(TEXT_2)),
                        ),
                )
                .child(meter(fraction, 120., 4., FOLDER_METER, METER_TRACK))
                .child(
                    div()
                        .id(("scan-drive", index))
                        .child(button(
                            "scan",
                            "Scan",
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
                    .w(px(560.))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(
                        div()
                            .text_size(px(18.))
                            .line_height(px(24.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Choose a drive to scan"),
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
                                    "Scan the open folder",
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
                                    .text_size(px(12.))
                                    .text_color(c(TEXT_3))
                                    .child(folder_text),
                            ),
                    ),
            )
    }
}

/// The scanned folder's own name, or the drive.
fn root_label(scan: &Scan) -> String {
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
                window.paint_path(path, rgba(0x1216159E));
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
                            11.,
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
                    if width >= 58. && height >= 34. {
                        paint_label(
                            "Free space",
                            rect.origin.x + px(5.),
                            rect.origin.y + px(3.),
                            width - 10.,
                            11.,
                            FontWeight::SEMIBOLD,
                            c(TEXT_2),
                            window,
                            cx,
                        );
                        paint_label(
                            &format_size(highlights.free),
                            rect.origin.x + px(5.),
                            rect.origin.y + px(16.),
                            width - 10.,
                            11.,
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
                    let mut color = c(scan.node(tile.node).category.color());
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
                    window.paint_quad(fill(face, c(info.category.color())));
                    let marked = highlights.marked.contains(&tile.node);
                    if marked {
                        paint_hatch(face, window);
                    }
                    if width >= 58. && height >= 17. {
                        if marked {
                            // The label sits on a patch of the tile's own
                            // colour so the hatching does not cross it.
                            let chip = Bounds::new(
                                rect.origin,
                                size(
                                    px((width - 1.)
                                        .min(info.name.chars().count() as f32 * 6.6 + 10.)),
                                    px(if height >= 30. { 30. } else { 16. }),
                                ),
                            );
                            window.paint_quad(fill(chip, c(info.category.color())));
                        }
                        paint_label(
                            &info.name,
                            rect.origin.x + px(4.),
                            rect.origin.y + px(2.),
                            width - 9.,
                            11.,
                            FontWeight::SEMIBOLD,
                            c(TILE_TEXT),
                            window,
                            cx,
                        );
                        if height >= 30. {
                            paint_label(
                                &format_size(info.size),
                                rect.origin.x + px(4.),
                                rect.origin.y + px(15.),
                                width - 9.,
                                11.,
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
                rgba(0xFFFFFFD9),
                gpui::BorderStyle::default(),
            ));
        }
        if let Some(rect) = outline(highlights.cursor) {
            window.paint_quad(quad(
                rect,
                px(0.),
                gpui::transparent_black(),
                px(2.),
                c(0xF4F7F5),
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
