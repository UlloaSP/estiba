//! Places on another machine: a share, a network drive with a letter, WSL.
//! One that does not answer would hold whatever asks it for as long as
//! Windows keeps trying, so the window never asks one itself. Estiba asks in
//! the background before it opens such a place, and for the space on such
//! a drive.

use std::{fs, path::PathBuf};

use gpui::{AppContext as _, Context};

use crate::{
    app::{Estiba, Mode, Tab},
    files,
    lang::tf,
};

#[derive(Default)]
pub struct Far {
    /// The place that is being asked whether it is there.
    connecting: Option<PathBuf>,
    /// The network drives are as they were last read. Not so at the start,
    /// and whenever the drives are looked at again.
    pub drives_read: bool,
    reading_drives: bool,
}

impl Estiba {
    /// Opens what the user named: a folder, or a file's folder with the
    /// file under the cursor. A place on another machine that the tab is
    /// not already on is asked about in the background first.
    pub fn open_place(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let here = self.tab().dir.ancestors().last();
        if !files::is_far(&path) || path.ancestors().last() == here {
            let is_file = path.is_file();
            self.show_place(path, is_file);
            return;
        }
        let place = files::volume_name(&path);
        self.notice = Some(tf!("Connecting to {}\u{2026}", place).into());
        self.far.connecting = Some(path.clone());
        cx.spawn(async move |this, cx| {
            let asked = path.clone();
            let found = cx
                .background_spawn(async move { fs::metadata(&asked).map(|found| found.is_file()) })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Something else was asked for meanwhile.
                if this.far.connecting.as_ref() != Some(&path) {
                    return;
                }
                this.far.connecting = None;
                match found {
                    Ok(is_file) => this.show_place(path, is_file),
                    Err(error) => {
                        this.notice = Some(tf!("{} could not be opened: {}", place, error).into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn show_place(&mut self, path: PathBuf, is_file: bool) {
        self.far.connecting = None;
        match path.parent() {
            Some(parent) if is_file => self.navigate(parent.to_path_buf(), Some(path)),
            _ => self.navigate(path, None),
        }
    }

    /// Opens each folder on another machine in a tab of its own once it has
    /// answered, the ones marked so in front. One that does not answer gets
    /// no tab.
    pub fn open_far_tabs(&mut self, folders: Vec<(PathBuf, bool)>, cx: &mut Context<Self>) {
        for (folder, in_front) in folders {
            cx.spawn(async move |this, cx| {
                let asked = folder.clone();
                let there = cx.background_spawn(async move { asked.is_dir() }).await;
                if !there {
                    return;
                }
                let _ = this.update(cx, |this, cx| {
                    let open = this.tabs.iter().position(|tab| tab.shows(&folder));
                    let index = open.unwrap_or_else(|| {
                        let mut tab = Tab::new(folder);
                        tab.layout = this.tab().layout;
                        this.tabs.push(tab);
                        this.tabs.len() - 1
                    });
                    if in_front {
                        this.mode = Mode::Browse;
                        this.select_tab(index);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Run before every frame: reads the network drives again in the
    /// background when they may have changed. Until they answer, the rail
    /// shows them as they were.
    pub fn sync_far(&mut self, cx: &mut Context<Self>) {
        if self.far.drives_read || self.far.reading_drives {
            return;
        }
        self.far.drives_read = true;
        self.far.reading_drives = true;
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_spawn(async move { files::drives(true) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.far.reading_drives = false;
                this.drives.retain(|drive| !drive.far);
                this.drives.extend(read);
                this.drives.sort_by_key(|drive| drive.letter);
                cx.notify();
            });
        })
        .detach();
    }
}
