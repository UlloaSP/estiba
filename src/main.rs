// No console window next to the app in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod archive;
mod assets;
mod carry;
mod caution;
mod checksum;
mod cleanup;
mod clip;
mod cloud;
mod commands;
mod compare;
mod deleted;
mod details;
mod disk;
mod docx;
mod duplicates;
mod explorer;
mod export;
mod far;
mod feed;
mod files;
mod find;
mod font;
mod git;
mod held;
mod hex;
mod html;
mod instance;
mod jump;
mod keys;
mod lang;
mod listing;
mod look;
mod markdown;
mod markup;
mod media;
mod mft;
mod numfmt;
mod odf;
mod odp;
mod ods;
mod odt;
mod office;
mod ooxml;
mod ops;
mod outside;
mod pack;
mod palette;
mod paper;
mod pdf;
mod photo;
mod picture;
mod places;
mod pptx;
mod preview;
mod query;
mod recycle;
mod scan;
mod search;
mod session;
mod settings;
mod settings_dialog;
mod sheet;
mod shell;
mod sizes;
mod slides;
mod special;
mod suggest;
mod sweep;
mod syntax;
mod tags;
mod theme;
mod thumb;
mod treemap;
mod ui;
mod update;
mod view_browse;
mod view_cleanup;
mod view_compare;
mod view_delete;
mod view_disk;
mod view_find;
mod view_jump;
mod view_palette;
mod view_paper;
mod view_pdf;
mod view_preview;
mod view_queue;
mod view_settings;
mod view_sheet;
mod view_shell;
mod view_slides;
mod view_special;
mod view_tags;
mod view_viewer;
mod viewer;
mod watch;
mod wic;
mod xlsx;

use gpui::{App, Bounds, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size};
use gpui_platform::application;

fn main() {
    // The copy that reads a file table for another opens no window, and
    // must not be taken for a second Estiba.
    if let Some(code) = mft::serve(std::env::args_os()) {
        std::process::exit(code);
    }
    let (restarted, asked) = app::started_with();
    let others = match instance::start(
        &std::env::current_exe().unwrap_or_default(),
        &settings::settings_folder(),
        asked.as_deref(),
        restarted,
    ) {
        instance::Start::First(others) => Some(others),
        instance::Start::Handed => return,
        instance::Start::Alone => None,
    };
    application()
        .with_assets(assets::Assets)
        .run(move |cx: &mut App| {
            if let Err(error) = assets::load_fonts(cx) {
                eprintln!("Could not load the bundled fonts: {error:#}");
            }
            let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(960.), px(600.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Estiba".into()),
                        appears_transparent: true,
                        traffic_light_position: None,
                    }),
                    ..Default::default()
                },
                |window, cx| {
                    let view = cx.new(app::Estiba::new);
                    view.update(cx, |app, cx| app.follow_windows(window, cx));
                    if let Some(others) = others {
                        view.update(cx, |app, cx| app.hear_other_copies(others, window, cx));
                    }
                    let focus = view.read(cx).focus.clone();
                    window.focus(&focus, cx);
                    view
                },
            )
            .detach_and_log_err(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            cx.activate(true);
        });
}
