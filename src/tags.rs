//! Tags: names the user gives to files and folders, to find them again
//! wherever they are. They are kept by path in a file of Estiba's own, so
//! nothing is written to the files themselves, and they follow what Estiba
//! renames or moves.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

use gpui::{AppContext, Context, ScrollStrategy, UniformListScrollHandle};
use serde::{Deserialize, Serialize};

use crate::{
    app::{Estiba, Mode},
    jump::type_in,
    lang::{t, tf},
    settings,
};

/// The longest a tag can be.
const NAME_MAX: usize = 40;

/// A name as it is kept: without space around it or runs of space in it.
/// `None` when nothing is left.
pub fn clean(name: &str) -> Option<String> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let name: String = name.chars().take(NAME_MAX).collect();
    (!name.is_empty()).then_some(name)
}

fn same(one: &str, other: &str) -> bool {
    one.to_lowercase() == other.to_lowercase()
}

#[derive(Serialize, Deserialize)]
struct Kept {
    path: String,
    tags: Vec<String>,
}

/// Which tags each file has. A file with none is not in it.
#[derive(Default, Clone, Debug, PartialEq)]
pub struct Store {
    files: HashMap<PathBuf, Vec<String>>,
}

impl Store {
    pub fn of(&self, path: &Path) -> &[String] {
        self.files.get(path).map_or(&[], Vec::as_slice)
    }

    /// Every tag with how many files have it, by name.
    pub fn names(&self) -> Vec<(String, usize)> {
        let mut names: Vec<(String, usize)> = Vec::new();
        for tag in self.files.values().flatten() {
            match names.iter_mut().find(|(name, _)| same(name, tag)) {
                Some((_, count)) => *count += 1,
                None => names.push((tag.clone(), 1)),
            }
        }
        names.sort_by_key(|(name, _)| name.to_lowercase());
        names
    }

    /// The files with a tag, by path.
    pub fn with(&self, tag: &str) -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = self
            .files
            .iter()
            .filter(|(_, tags)| tags.iter().any(|held| same(held, tag)))
            .map(|(path, _)| path.clone())
            .collect();
        paths.sort();
        paths
    }

    /// How many of `paths` have a tag.
    pub fn held(&self, paths: &[PathBuf], tag: &str) -> usize {
        paths
            .iter()
            .filter(|path| self.of(path).iter().any(|held| same(held, tag)))
            .count()
    }

    /// Puts a tag on every one of `paths`, or takes it off them all when
    /// they all have it. A tag that exists keeps the spelling it has.
    pub fn toggle(&mut self, paths: &[PathBuf], tag: &str) {
        let Some(tag) = clean(tag) else {
            return;
        };
        let known = self.names().into_iter().find(|(name, _)| same(name, &tag));
        let tag = known.map_or(tag, |(name, _)| name);
        let off = self.held(paths, &tag) == paths.len();
        for path in paths {
            let tags = self.files.entry(path.clone()).or_default();
            tags.retain(|held| !same(held, &tag));
            if !off {
                tags.push(tag.clone());
                tags.sort_by_key(|held| held.to_lowercase());
            }
            if tags.is_empty() {
                self.files.remove(path);
            }
        }
    }

    /// Follows what was renamed or moved, and lets go of what is gone.
    /// True when that changed anything.
    pub fn changed(&mut self, gone: &[PathBuf], renamed: &[(PathBuf, PathBuf)]) -> bool {
        let before = self.files.len();
        let mut moved = false;
        // A rename comes as gone under the old name too, so what was
        // renamed is followed first.
        for (from, to) in renamed {
            let inside: Vec<PathBuf> = self
                .files
                .keys()
                .filter(|path| path.starts_with(from))
                .cloned()
                .collect();
            for path in inside {
                let Some(tags) = self.files.remove(&path) else {
                    continue;
                };
                let rest = path.strip_prefix(from).unwrap_or(Path::new(""));
                let now = if rest.as_os_str().is_empty() {
                    to.clone()
                } else {
                    to.join(rest)
                };
                self.files.insert(now, tags);
                moved = true;
            }
        }
        self.files
            .retain(|path, _| !gone.iter().any(|gone| path.starts_with(gone)));
        moved || self.files.len() != before
    }

    /// Lets go of these files. True when any of them had a tag.
    pub fn forget(&mut self, paths: &[PathBuf]) -> bool {
        let before = self.files.len();
        for path in paths {
            self.files.remove(path);
        }
        self.files.len() != before
    }

    pub fn load() -> Store {
        let kept: Vec<Kept> = settings::tags_file()
            .and_then(|file| fs::read_to_string(file).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let files = kept
            .into_iter()
            .filter(|kept| !kept.tags.is_empty())
            .map(|kept| (PathBuf::from(kept.path), kept.tags))
            .collect();
        Store { files }
    }

    pub fn save(&self) {
        let Some(file) = settings::tags_file() else {
            return;
        };
        let mut kept: Vec<Kept> = self
            .files
            .iter()
            .filter_map(|(path, tags)| {
                Some(Kept {
                    path: path.to_str()?.to_string(),
                    tags: tags.clone(),
                })
            })
            .collect();
        kept.sort_by(|one, other| one.path.cmp(&other.path));
        if let Some(folder) = file.parent() {
            let _ = fs::create_dir_all(folder);
        }
        if let Ok(text) = serde_json::to_string_pretty(&kept) {
            let _ = fs::write(file, text);
        }
    }
}

/// The files that are no longer where their tags say, on drives that are
/// there to be asked.
fn lost(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    paths
        .into_iter()
        .filter(|path| {
            let drive_is_there = path.ancestors().last().is_some_and(Path::exists);
            drive_is_there && path.symlink_metadata().is_err()
        })
        .collect()
}

/// What the list of tags is showing.
#[derive(Clone, PartialEq, Debug)]
pub enum Showing {
    /// The tags to put on these files, or to take off them.
    Give(Vec<PathBuf>),
    /// Every tag there is.
    All,
    /// The files with this tag.
    Of(String),
}

#[derive(Clone, PartialEq, Debug)]
pub enum Row {
    /// A tag, with how many files have it: of the ones in hand, or of all.
    Tag {
        name: String,
        count: usize,
    },
    /// The name that was typed, which no tag has yet.
    New(String),
    File(PathBuf),
}

pub struct TagList {
    /// What was typed to narrow the list. The caret stays at its end.
    pub query: String,
    pub showing: Showing,
    pub rows: Vec<Row>,
    pub cursor: usize,
    pub scroll: UniformListScrollHandle,
}

#[derive(Default)]
pub struct Tags {
    pub store: Store,
    pub list: Option<TagList>,
    /// The files that are gone have been looked for.
    checked: bool,
    /// What changed has still to be written down.
    unsaved: bool,
}

impl Tags {
    pub fn load() -> Tags {
        Tags {
            store: Store::load(),
            list: None,
            checked: false,
            unsaved: false,
        }
    }

    /// Follows what Estiba renamed, moved or deleted.
    pub fn changed(&mut self, gone: &[PathBuf], renamed: &[(PathBuf, PathBuf)]) {
        self.unsaved |= self.store.changed(gone, renamed);
    }

    /// The tags of a file as one line, or `None` when it has none.
    pub fn line(&self, path: &Path) -> Option<String> {
        let tags = self.store.of(path);
        (!tags.is_empty()).then(|| tags.join(", "))
    }
}

/// The rows of the list for what it shows and what was typed.
pub fn rows(store: &Store, showing: &Showing, query: &str) -> Vec<Row> {
    let typed = query.trim().to_lowercase();
    let answers = |name: &str| typed.is_empty() || name.to_lowercase().contains(&typed);
    match showing {
        Showing::Give(paths) => {
            let names = store.names();
            let known = names.iter().any(|(name, _)| same(name, query.trim()));
            let mut rows: Vec<Row> = names
                .into_iter()
                .filter(|(name, _)| answers(name))
                .map(|(name, _)| Row::Tag {
                    count: store.held(paths, &name),
                    name,
                })
                .collect();
            if let Some(name) = clean(query).filter(|_| !known) {
                rows.insert(0, Row::New(name));
            }
            rows
        }
        Showing::All => store
            .names()
            .into_iter()
            .filter(|(name, _)| answers(name))
            .map(|(name, count)| Row::Tag { name, count })
            .collect(),
        Showing::Of(tag) => store
            .with(tag)
            .into_iter()
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| answers(&name.to_string_lossy()))
            })
            .map(Row::File)
            .collect(),
    }
}

impl Estiba {
    /// Run before every frame: writes down what changed, and once, in the
    /// background, lets go of the tagged files that are no longer there.
    pub fn sync_tags(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.tags.unsaved) {
            let store = self.tags.store.clone();
            cx.background_spawn(async move { store.save() }).detach();
            self.fill_tag_list();
        }
        if std::mem::replace(&mut self.tags.checked, true) {
            return;
        }
        let paths: Vec<PathBuf> = self.tags.store.files.keys().cloned().collect();
        if paths.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let lost = cx.background_spawn(async move { lost(paths) }).await;
            this.update(cx, |this, cx| {
                if this.tags.store.forget(&lost) {
                    this.tags_changed(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Has the tags written down, and brings the open list up to date.
    pub fn tags_changed(&mut self, cx: &mut Context<Self>) {
        self.tags.unsaved = true;
        self.fill_tag_list();
        cx.notify();
    }

    fn fill_tag_list(&mut self) {
        let tags = &mut self.tags;
        if let Some(list) = &mut tags.list {
            list.rows = rows(&tags.store, &list.showing, &list.query);
            list.cursor = list.cursor.min(list.rows.len().saturating_sub(1));
        }
    }

    fn open_tag_list(&mut self, showing: Showing) {
        self.menu = None;
        self.input = None;
        self.tags.list = Some(TagList {
            query: String::new(),
            rows: rows(&self.tags.store, &showing, ""),
            showing,
            cursor: 0,
            scroll: UniformListScrollHandle::new(),
        });
    }

    /// Opens the list of tags for what is selected, or for the entry under
    /// the cursor.
    pub fn tag_selection(&mut self) {
        if self.mode != Mode::Browse {
            return;
        }
        if self.in_bin() {
            self.notice = Some(t("What is in the Recycle Bin cannot be tagged.").into());
            return;
        }
        let paths: Vec<PathBuf> = self.targets().into_iter().map(|entry| entry.path).collect();
        if !paths.is_empty() {
            self.open_tag_list(Showing::Give(paths));
        }
    }

    /// Opens the list of every tag, or closes the list that is open.
    pub fn toggle_tag_list(&mut self) {
        if self.tags.list.take().is_none() {
            self.open_tag_list(Showing::All);
        }
    }

    /// What Enter and a click do with a row: put the tag on or take it off,
    /// open the tag, or show the file in its folder.
    pub fn pick_tag_row(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(list) = &mut self.tags.list else {
            return;
        };
        let Some(row) = list.rows.get(index).cloned() else {
            return;
        };
        list.cursor = index;
        match (list.showing.clone(), row) {
            (Showing::Give(paths), Row::Tag { name, .. } | Row::New(name)) => {
                self.tags.store.toggle(&paths, &name);
                list.query.clear();
                self.tags_changed(cx);
                // The cursor stays on the tag that was just given.
                if let Some(list) = &mut self.tags.list {
                    let given =
                        |row: &Row| matches!(row, Row::Tag { name: held, .. } if same(held, &name));
                    list.cursor = list.rows.iter().position(given).unwrap_or(0);
                }
            }
            (Showing::All, Row::Tag { name, .. }) => self.open_tag_list(Showing::Of(name)),
            (_, Row::File(path)) => self.show_tagged(path),
            _ => {}
        }
    }

    /// Shows a tagged file in its folder, with the cursor on it.
    fn show_tagged(&mut self, path: PathBuf) {
        self.tags.list = None;
        self.close_viewer();
        self.mode = Mode::Browse;
        let Some(parent) = path.parent() else {
            self.navigate(path, None);
            return;
        };
        self.navigate(parent.to_path_buf(), Some(path.clone()));
        let on_it = |this: &Estiba| this.tab().current().is_some_and(|entry| entry.path == path);
        if self.tab().dir != parent || on_it(self) {
            return;
        }
        if !self.show_hidden {
            self.show_hidden = true;
            self.reload_tab(Some(path.clone()));
            if on_it(self) {
                return;
            }
            self.show_hidden = false;
            self.reload_tab(None);
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        self.notice = Some(tf!("{} is no longer there.", name).into());
    }

    /// Takes the tag on show off the file under the cursor.
    fn untag_row(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(list) = &self.tags.list else {
            return;
        };
        if let (Showing::Of(tag), Some(Row::File(path))) = (&list.showing, list.rows.get(index)) {
            let (tag, path) = (tag.clone(), path.clone());
            self.tags.store.toggle(&[path], &tag);
            self.tags_changed(cx);
        }
    }

    pub fn tags_key(
        &mut self,
        key: &str,
        typed: Option<&str>,
        control: bool,
        plain: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(list) = &mut self.tags.list else {
            return;
        };
        let last = list.rows.len().saturating_sub(1);
        let cursor = list.cursor;
        let before = list.query.len();
        match key {
            "escape" => self.tags.list = None,
            "down" => list.cursor = (cursor + 1).min(last),
            "up" => list.cursor = cursor.saturating_sub(1),
            "pagedown" => list.cursor = (cursor + 10).min(last),
            "pageup" => list.cursor = cursor.saturating_sub(10),
            "home" => list.cursor = 0,
            "end" => list.cursor = last,
            "enter" => self.pick_tag_row(cursor, cx),
            "delete" => self.untag_row(cursor, cx),
            // With nothing typed, back from the files of a tag to the tags.
            "backspace" if list.query.is_empty() => {
                if matches!(list.showing, Showing::Of(_)) {
                    self.open_tag_list(Showing::All);
                }
            }
            _ => type_in(&mut list.query, key, typed, control, plain, cx),
        }
        if self
            .tags
            .list
            .as_ref()
            .is_some_and(|list| list.query.len() != before)
        {
            self.fill_tag_list();
            if let Some(list) = &mut self.tags.list {
                list.cursor = 0;
            }
        }
        if let Some(list) = &self.tags.list {
            list.scroll.scroll_to_item(list.cursor, ScrollStrategy::Top);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(text: &str) -> PathBuf {
        PathBuf::from(text)
    }

    #[test]
    fn a_tag_goes_on_what_lacks_it_and_comes_off_when_all_have_it() {
        let mut store = Store::default();
        let (tea, rope) = (path(r"C:\hold\tea.txt"), path(r"C:\hold\rope.txt"));
        store.toggle(std::slice::from_ref(&tea), "  To   check ");
        assert_eq!(store.of(&tea), ["To check"]);

        // The spelling a tag has is the one it keeps.
        store.toggle(&[tea.clone(), rope.clone()], "to check");
        assert_eq!(store.of(&rope), ["To check"]);
        assert_eq!(store.of(&tea), ["To check"]);
        store.toggle(std::slice::from_ref(&rope), "Later");
        assert_eq!(store.of(&rope), ["Later", "To check"]);
        assert_eq!(
            store.names(),
            [("Later".to_string(), 1), ("To check".to_string(), 2)]
        );
        assert_eq!(store.with("TO CHECK"), [rope.clone(), tea.clone()]);

        store.toggle(&[tea.clone(), rope.clone()], "To check");
        assert!(store.of(&tea).is_empty());
        assert_eq!(store.names(), [("Later".to_string(), 1)]);
        store.toggle(&[tea], "   ");
        assert_eq!(store.names().len(), 1);
    }

    #[test]
    fn tags_follow_a_rename_and_leave_with_what_is_gone() {
        let mut store = Store::default();
        let inside = path(r"C:\hold\crates\tea.txt");
        let beside = path(r"C:\hold\rope.txt");
        store.toggle(&[inside.clone(), beside.clone()], "cargo");

        let (old, new) = (path(r"C:\hold\crates"), path(r"C:\hold\boxes"));
        assert!(store.changed(std::slice::from_ref(&old), &[(old.clone(), new)]));
        assert_eq!(store.of(&path(r"C:\hold\boxes\tea.txt")), ["cargo"]);
        assert!(store.of(&inside).is_empty());

        assert!(store.changed(&[path(r"C:\hold\boxes")], &[]));
        assert_eq!(store.with("cargo"), [beside]);
        assert!(!store.changed(&[path(r"C:\elsewhere")], &[]));
    }

    #[test]
    fn the_list_offers_what_was_typed_as_a_new_tag() {
        let mut store = Store::default();
        let tea = path(r"C:\hold\tea.txt");
        store.toggle(std::slice::from_ref(&tea), "cargo");
        store.toggle(&[path(r"C:\hold\rope.txt")], "later");
        let give = Showing::Give(vec![tea.clone()]);

        assert_eq!(
            rows(&store, &give, ""),
            [
                Row::Tag {
                    name: "cargo".into(),
                    count: 1
                },
                Row::Tag {
                    name: "later".into(),
                    count: 0
                },
            ]
        );
        assert_eq!(
            rows(&store, &give, "car"),
            [
                Row::New("car".into()),
                Row::Tag {
                    name: "cargo".into(),
                    count: 1
                },
            ]
        );
        assert_eq!(
            rows(&store, &give, "Cargo"),
            [Row::Tag {
                name: "cargo".into(),
                count: 1
            }]
        );
        assert_eq!(rows(&store, &Showing::All, "lat").len(), 1);
        assert_eq!(
            rows(&store, &Showing::Of("cargo".into()), "tea"),
            [Row::File(tea)]
        );
    }
}
