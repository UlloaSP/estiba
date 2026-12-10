//! The user's own bookmarks, the count of where they stop, and the list of
//! folders to go to: the recent ones and the bookmarks.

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
    pub list: Option<PlaceList>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PlaceKind {
    Recent,
    /// One of the bookmarks every rail has.
    Fixed,
    /// A bookmark the user added.
    Own,
}

/// A folder to go to.
pub struct Place {
    pub path: PathBuf,
    pub label: String,
    pub icon: &'static str,
    pub kind: PlaceKind,
}

/// The list of folders to go to, open over the window.
pub struct PlaceList {
    pub places: Vec<Place>,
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
            list: None,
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
        self.places.own.iter().any(|own| places::same(own, folder))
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

    /// The folders the user stopped in last that the rail does not show
    /// already as bookmarks, the latest first.
    pub fn recent_folders(&self) -> impl Iterator<Item = &PathBuf> {
        self.places
            .visited
            .folders
            .iter()
            .map(|visit| &visit.path)
            .filter(|path| !self.is_bookmarked(path) && !self.is_fixed_bookmark(path))
    }

    /// The recent folders, then the bookmarks in the order of the rail. The
    /// open folder is not among the recent ones: nobody goes to where they
    /// already are.
    fn places_to_go(&self) -> Vec<Place> {
        let here = &self.tab().dir;
        let recent = self
            .recent_folders()
            .filter(|path| !places::same(path, here))
            .take(RECENT_IN_LIST)
            .map(|path| Place {
                path: path.clone(),
                label: places::name_of(path),
                icon: "icons/clock.svg",
                kind: PlaceKind::Recent,
            });
        let fixed = self.bookmarks.iter().map(|bookmark| Place {
            path: bookmark.path.clone(),
            label: bookmark.label.to_string(),
            icon: bookmark.icon,
            kind: PlaceKind::Fixed,
        });
        let own = self.places.own.iter().map(|path| Place {
            path: path.clone(),
            label: places::name_of(path),
            icon: "icons/star.svg",
            kind: PlaceKind::Own,
        });
        recent.chain(fixed).chain(own).collect()
    }

    pub fn toggle_places(&mut self) {
        self.places.list = match self.places.list {
            Some(_) => None,
            None => Some(PlaceList {
                places: self.places_to_go(),
                cursor: 0,
                scroll: UniformListScrollHandle::new(),
            }),
        };
        self.menu = None;
        self.input = None;
        self.queue_panel = None;
        self.updates.panel = None;
    }

    /// Goes to a folder from the list or the rail. A recent one that is
    /// gone while its drive is there is not coming back, and is forgotten.
    pub fn go_to_place(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        self.places.list = None;
        self.mode = Mode::Browse;
        let gone = !folder.is_dir() && folder.ancestors().last().is_some_and(Path::is_dir);
        self.navigate(folder.clone(), None);
        if gone && self.places.visited.forget(&folder) {
            self.keep_visits(cx);
        }
    }

    /// Forgets a recent folder, or takes a bookmark the user added out of
    /// the rail. The bookmarks every rail has stay.
    pub fn forget_place(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(list) = &self.places.list else {
            return;
        };
        let Some(place) = list.places.get(index) else {
            return;
        };
        let path = place.path.clone();
        match place.kind {
            PlaceKind::Recent => {
                self.places.visited.forget(&path);
                self.keep_visits(cx);
            }
            PlaceKind::Own => {
                self.places.own.retain(|own| !places::same(own, &path));
                self.keep_bookmarks(cx);
            }
            PlaceKind::Fixed => {
                self.notice = Some(format!("{} is always in the rail.", place.label).into());
                return;
            }
        }
        let places = self.places_to_go();
        if let Some(list) = &mut self.places.list {
            list.cursor = list.cursor.min(places.len().saturating_sub(1));
            list.places = places;
        }
    }

    pub fn places_key(&mut self, key: &str, control: bool, cx: &mut Context<Self>) {
        let Some(list) = &mut self.places.list else {
            return;
        };
        let last = list.places.len().saturating_sub(1);
        let cursor = list.cursor;
        match key {
            "escape" => self.places.list = None,
            "g" if control => self.places.list = None,
            "down" => list.cursor = (cursor + 1).min(last),
            "up" => list.cursor = cursor.saturating_sub(1),
            "pagedown" => list.cursor = (cursor + 10).min(last),
            "pageup" => list.cursor = cursor.saturating_sub(10),
            "home" => list.cursor = 0,
            "end" => list.cursor = last,
            "enter" => {
                if let Some(place) = list.places.get(cursor) {
                    let folder = place.path.clone();
                    self.go_to_place(folder, cx);
                }
            }
            "delete" => self.forget_place(cursor, cx),
            _ => {}
        }
        if let Some(list) = &self.places.list {
            list.scroll.scroll_to_item(list.cursor, ScrollStrategy::Top);
        }
    }
}
