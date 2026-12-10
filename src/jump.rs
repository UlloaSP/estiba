//! The user's own bookmarks, the count of where they stop, and the list of
//! recent folders.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use gpui::{AppContext as _, Context, ScrollStrategy, UniformListScrollHandle};

use crate::{
    app::{Estiba, Mode},
    places::{self, Visited},
    settings::Settings,
};

/// A folder counts as visited once the user has stayed this long. The ones
/// they only pass through on the way down a drive do not.
const STAY: Duration = Duration::from_millis(1500);

/// How many recent folders the rail shows, and how many the list does.
pub const RECENT_IN_RAIL: usize = 5;
const RECENT_IN_LIST: usize = 50;

pub struct Places {
    /// The user's bookmarks, in the order they were added.
    pub own: Vec<PathBuf>,
    pub visited: Visited,
    /// The folder that was in front at the last draw.
    seen: Option<PathBuf>,
    /// How many times that changed, so that a wait knows it is the last one.
    arrivals: u64,
    pub recent: Option<Recent>,
}

/// The list of recent folders, open over the window.
pub struct Recent {
    pub folders: Vec<PathBuf>,
    pub cursor: usize,
    pub scroll: UniformListScrollHandle,
}

impl Places {
    pub fn load(settings: &Settings) -> Places {
        Places {
            own: settings.bookmarks.clone(),
            visited: Visited::load(),
            seen: None,
            arrivals: 0,
            recent: None,
        }
    }
}

impl Estiba {
    /// Run before every frame: counts a visit to the folder in front once
    /// the user has stayed in it for a moment.
    pub fn sync_visits(&mut self, cx: &mut Context<Self>) {
        let folder = &self.tab().dir;
        if self.places.seen.as_ref() == Some(folder) {
            return;
        }
        let folder = folder.clone();
        self.places.seen = Some(folder.clone());
        self.places.arrivals += 1;
        let arrival = self.places.arrivals;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STAY).await;
            let _ = this.update(cx, |this, cx| {
                if this.places.arrivals != arrival || this.tab().error.is_some() {
                    return;
                }
                this.places.visited.record(&folder, places::now());
                this.keep_visits(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn keep_visits(&self, cx: &mut Context<Self>) {
        let visited = self.places.visited.clone();
        cx.background_spawn(async move { visited.save() }).detach();
    }

    fn keep_bookmarks(&self, cx: &mut Context<Self>) {
        let bookmarks = self.places.own.clone();
        cx.background_spawn(async move {
            let mut settings = Settings::load();
            settings.bookmarks = bookmarks;
            settings.save();
        })
        .detach();
    }

    pub fn is_bookmarked(&self, folder: &Path) -> bool {
        self.places
            .own
            .iter()
            .any(|own| places::same(own, folder))
    }

    /// Whether the rail has this folder whatever the user does.
    pub fn is_fixed_bookmark(&self, folder: &Path) -> bool {
        self.bookmarks
            .iter()
            .any(|bookmark| places::same(&bookmark.path, folder))
    }

    /// Keeps the open folder in the rail, or takes it out again.
    pub fn toggle_bookmark(&mut self, cx: &mut Context<Self>) {
        let folder = self.tab().dir.clone();
        if let Some(fixed) = self
            .bookmarks
            .iter()
            .find(|bookmark| places::same(&bookmark.path, &folder))
        {
            self.notice = Some(format!("{} is always in the rail.", fixed.label).into());
            return;
        }
        let name = places::name_of(&folder);
        let at = self
            .places
            .own
            .iter()
            .position(|own| places::same(own, &folder));
        self.notice = Some(match at {
            Some(index) => {
                self.places.own.remove(index);
                format!("{name} is no longer a bookmark.").into()
            }
            None => {
                self.places.own.push(folder);
                format!("{name} is now a bookmark.").into()
            }
        });
        self.keep_bookmarks(cx);
    }

    pub fn remove_bookmark(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.places.own.len() {
            self.places.own.remove(index);
            self.keep_bookmarks(cx);
        }
    }

    fn recent_folders(&self) -> Vec<PathBuf> {
        self.places
            .visited
            .recent(&self.tab().dir)
            .take(RECENT_IN_LIST)
            .cloned()
            .collect()
    }

    pub fn toggle_recent(&mut self) {
        self.places.recent = match self.places.recent {
            Some(_) => None,
            None => Some(Recent {
                folders: self.recent_folders(),
                cursor: 0,
                scroll: UniformListScrollHandle::new(),
            }),
        };
        self.menu = None;
        self.input = None;
        self.queue_panel = None;
        self.updates.panel = None;
    }

    /// Goes to a folder from the list or the rail. One that is gone while
    /// its drive is there is not coming back, and leaves the list.
    pub fn go_to_place(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        self.places.recent = None;
        self.mode = Mode::Browse;
        let gone = !folder.is_dir() && folder.ancestors().last().is_some_and(Path::is_dir);
        self.navigate(folder.clone(), None);
        if gone {
            self.forget_place(&folder, cx);
        }
    }

    pub fn forget_place(&mut self, folder: &Path, cx: &mut Context<Self>) {
        if !self.places.visited.forget(folder) {
            return;
        }
        self.keep_visits(cx);
        let folders = self.recent_folders();
        if let Some(recent) = &mut self.places.recent {
            recent.cursor = recent.cursor.min(folders.len().saturating_sub(1));
            recent.folders = folders;
        }
    }

    pub fn recent_key(&mut self, key: &str, control: bool, cx: &mut Context<Self>) {
        let Some(recent) = &mut self.places.recent else {
            return;
        };
        let last = recent.folders.len().saturating_sub(1);
        let cursor = recent.cursor;
        match key {
            "escape" => self.places.recent = None,
            "p" if control => self.places.recent = None,
            "down" => recent.cursor = (cursor + 1).min(last),
            "up" => recent.cursor = cursor.saturating_sub(1),
            "pagedown" => recent.cursor = (cursor + 10).min(last),
            "pageup" => recent.cursor = cursor.saturating_sub(10),
            "home" => recent.cursor = 0,
            "end" => recent.cursor = last,
            "enter" => {
                if let Some(folder) = recent.folders.get(cursor).cloned() {
                    self.go_to_place(folder, cx);
                }
            }
            "delete" => {
                if let Some(folder) = recent.folders.get(cursor).cloned() {
                    self.forget_place(&folder, cx);
                }
            }
            _ => {}
        }
        if let Some(recent) = &self.places.recent {
            recent
                .scroll
                .scroll_to_item(recent.cursor, ScrollStrategy::Top);
        }
    }
}
