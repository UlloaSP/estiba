//! The user's own bookmarks, the count of where they stop, and the list of
//! folders to go to: the recent ones and the bookmarks, or the ones that
//! answer what is typed.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use gpui::{AppContext as _, Context, ScrollStrategy, UniformListScrollHandle};

use crate::{
    app::{Estiba, Mode},
    places::{self, Visited},
    settings::Settings,
    special,
};

/// A folder counts as visited once the user has stayed this long. The ones
/// they only pass through on the way down a drive do not.
const STAY: Duration = Duration::from_millis(1500);

/// How many recent folders the rail shows, and how many folders the list
/// does: the recent ones, or the ones that answer what is typed.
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
    /// What was typed to narrow the list. The caret stays at its end.
    pub query: String,
    pub places: Vec<Place>,
    pub cursor: usize,
    pub scroll: UniformListScrollHandle,
}

/// Types into the field of a list. The caret stays at the end: letters,
/// Backspace, Ctrl+Backspace for a word, and Ctrl+V.
pub fn type_in(
    query: &mut String,
    key: &str,
    typed: Option<&str>,
    control: bool,
    plain: bool,
    cx: &mut Context<Estiba>,
) {
    match key {
        "backspace" if control => {
            let kept = query.trim_end();
            let cut = kept.rfind(' ').map_or(0, |space| space + 1);
            query.truncate(cut);
        }
        "backspace" => {
            query.pop();
        }
        "v" if control => {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                query.push_str(text.lines().next().unwrap_or(""));
            }
        }
        _ => {
            if plain
                && let Some(typed) = typed
                && !typed.chars().any(char::is_control)
            {
                query.push_str(typed);
            }
        }
    }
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
        // Only a folder on disk is somewhere to go back to by name.
        if special::name(&folder).is_some() {
            return;
        }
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
        special::name(folder).is_some()
            || self
                .bookmarks
                .iter()
                .any(|bookmark| places::same(&bookmark.path, folder))
    }

    /// Keeps the open folder in the rail, or takes it out again.
    pub fn toggle_bookmark(&mut self, cx: &mut Context<Self>) {
        let folder = self.tab().dir.clone();
        if let Some(place) = special::name(&folder) {
            self.notice = Some(format!("The {place} is always in the rail.").into());
            return;
        }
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

    fn fixed_places(&self) -> impl Iterator<Item = Place> {
        self.bookmarks.iter().map(|bookmark| Place {
            path: bookmark.path.clone(),
            label: bookmark.label.to_string(),
            icon: bookmark.icon,
            kind: PlaceKind::Fixed,
        })
    }

    fn own_places(&self) -> impl Iterator<Item = Place> {
        self.places.own.iter().map(|path| Place {
            path: path.clone(),
            label: places::name_of(path),
            icon: "icons/star.svg",
            kind: PlaceKind::Own,
        })
    }

    /// With nothing typed, the recent folders, then the bookmarks in the
    /// order of the rail. With something typed, every folder the user has
    /// been in and every bookmark that answers it, the best first. The open
    /// folder is left out: nobody goes to where they already are.
    fn places_to_go(&self, query: &str) -> Vec<Place> {
        let here = &self.tab().dir;
        let recent = |path: &PathBuf| Place {
            path: path.clone(),
            label: places::name_of(path),
            icon: "icons/clock.svg",
            kind: PlaceKind::Recent,
        };
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        if words.is_empty() {
            return self
                .recent_folders()
                .filter(|path| !places::same(path, here))
                .take(RECENT_IN_LIST)
                .map(recent)
                .chain(self.fixed_places())
                .chain(self.own_places())
                .collect();
        }

        // A folder is as good as it fits what was typed, times how much
        // it is used. A bookmark counts as used even when it never was.
        let now = places::now();
        let visited = &self.places.visited.folders;
        let bookmarks = self.fixed_places().chain(self.own_places()).map(|place| {
            let weight = visited
                .iter()
                .find(|visit| places::same(&visit.path, &place.path))
                .map_or(0., |visit| visit.weight(now));
            (place, weight + 1.)
        });
        let rest = visited
            .iter()
            .filter(|visit| {
                !self.is_bookmarked(&visit.path) && !self.is_fixed_bookmark(&visit.path)
            })
            .map(|visit| (recent(&visit.path), visit.weight(now)));
        let mut found: Vec<(f32, Place)> = bookmarks
            .chain(rest)
            .filter(|(place, _)| !places::same(&place.path, here))
            .filter_map(|(place, weight)| {
                let fit = places::answers(&words, &place.path, &place.label)?;
                Some((fit * weight, place))
            })
            .collect();
        found.sort_by(|a, b| {
            b.0.total_cmp(&a.0)
                .then_with(|| a.1.label.to_lowercase().cmp(&b.1.label.to_lowercase()))
        });
        found
            .into_iter()
            .take(RECENT_IN_LIST)
            .map(|(_, place)| place)
            .collect()
    }

    pub fn toggle_places(&mut self) {
        self.places.list = match self.places.list {
            Some(_) => None,
            None => Some(PlaceList {
                query: String::new(),
                places: self.places_to_go(""),
                cursor: 0,
                scroll: UniformListScrollHandle::new(),
            }),
        };
        self.menu = None;
        self.input = None;
        self.queue_panel = None;
        self.updates.panel = None;
        self.palette = None;
    }

    /// Goes to a folder from the list or the rail. A recent one that is
    /// gone while its drive is there is not coming back, and is forgotten.
    pub fn go_to_place(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        self.places.list = None;
        self.mode = Mode::Browse;
        // One on another machine may only be out of reach, and asking it
        // here would hold the window.
        if crate::files::is_far(&folder) {
            self.open_place(folder, cx);
            return;
        }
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
        let query = list.query.clone();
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
        let places = self.places_to_go(&query);
        if let Some(list) = &mut self.places.list {
            list.cursor = list.cursor.min(places.len().saturating_sub(1));
            list.places = places;
        }
    }

    /// The keys of the list. The arrows and the page keys move, and
    /// anything that types narrows the list to what answers it.
    pub fn places_key(
        &mut self,
        key: &str,
        typed: Option<&str>,
        control: bool,
        plain: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(list) = &mut self.places.list else {
            return;
        };
        let last = list.places.len().saturating_sub(1);
        let cursor = list.cursor;
        let before = list.query.len();
        match key {
            "escape" => self.places.list = None,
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
            _ => type_in(&mut list.query, key, typed, control, plain, cx),
        }
        let Some(list) = &self.places.list else {
            return;
        };
        if list.query.len() != before {
            let query = list.query.clone();
            let places = self.places_to_go(&query);
            if let Some(list) = &mut self.places.list {
                list.places = places;
                list.cursor = 0;
            }
        }
        if let Some(list) = &self.places.list {
            list.scroll.scroll_to_item(list.cursor, ScrollStrategy::Top);
        }
    }
}
