//! Panes that show something other than a folder on disk. The Recycle Bin is
//! one: a pane lists it under a path of its own, and what can be done there
//! is to put items back or to delete them for good.

use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    rc::Rc,
    time::SystemTime,
};

use gpui::{AppContext as _, Context, SharedString};

use crate::{
    app::{Action, Estiba, Tab},
    deleted,
    files::{self, Entry},
    recycle,
    theme::Category,
};

/// The path a pane has while it shows the Recycle Bin. Explorer knows it by
/// the same name, so it can be typed into the path field of either.
const BIN: &str = "shell:RecycleBinFolder";

pub fn bin() -> PathBuf {
    PathBuf::from(BIN)
}

pub fn is_bin(path: &Path) -> bool {
    path.as_os_str().eq_ignore_ascii_case(BIN)
}

/// What a tab and a crumb call a place that is not a folder on disk.
pub fn name(path: &Path) -> Option<&'static str> {
    is_bin(path).then_some("Recycle Bin")
}

/// The folder above, for the places that have one.
pub fn parent(path: &Path) -> Option<&Path> {
    if is_bin(path) {
        return None;
    }
    path.parent()
}

/// The chain of crumbs that leads to `path`.
pub fn crumbs(path: &Path) -> Vec<(String, PathBuf)> {
    match name(path) {
        Some(name) => vec![(name.to_string(), path.to_path_buf())],
        None => files::ancestors(path),
    }
}

/// The Recycle Bin as it was last read.
#[derive(Default)]
pub struct Bin {
    pub items: Rc<Vec<recycle::Item>>,
    by_id: HashMap<PathBuf, usize>,
    /// Bytes and items in it, for the rail.
    pub total: Option<(u64, u64)>,
    /// It was read at least once.
    pub read: bool,
    /// How much it holds was asked at least once.
    asked: bool,
    reading: bool,
    /// Something may have changed in it since it was read.
    stale: bool,
    pub error: Option<SharedString>,
    /// Items are going back or being deleted.
    busy: bool,
}

impl Bin {
    pub fn item(&self, id: &Path) -> Option<&recycle::Item> {
        self.by_id.get(id).map(|&index| &self.items[index])
    }

    /// Whether every one of `paths` is an item of the bin.
    pub fn holds(&self, paths: &[PathBuf]) -> bool {
        !paths.is_empty() && paths.iter().all(|path| self.by_id.contains_key(path))
    }

    /// Has the bin read again before the next frame.
    pub fn changed(&mut self) {
        self.stale = true;
    }

    fn entries(&self) -> Vec<Entry> {
        let mut entries: Vec<Entry> = self
            .items
            .iter()
            .map(|item| Entry {
                category: if item.is_dir {
                    Category::Other
                } else {
                    Category::from_name(&item.name)
                },
                name: item.name.clone().into(),
                path: item.id.clone(),
                is_dir: item.is_dir,
                size: item.size,
                // The date the list is ordered by is the one that matters
                // here: when it was deleted.
                modified: Some(item.deleted),
                hidden: false,
                cloud: false,
            })
            .collect();
        entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| files::compare_names(&a.name, &b.name))
                .then_with(|| a.path.cmp(&b.path))
        });
        entries
    }
}

#[derive(Default)]
pub struct Special {
    pub bin: Bin,
}

const BIN_MENU: [Option<Action>; 8] = [
    Some(Action::Restore),
    None,
    Some(Action::SelectAll),
    Some(Action::Invert),
    None,
    Some(Action::DeleteForever),
    None,
    Some(Action::Undo),
];

impl Estiba {
    /// Whether the pane with the keys shows the Recycle Bin.
    pub fn in_bin(&self) -> bool {
        is_bin(&self.tab().dir)
    }

    /// Whether a pane can show `dir`.
    pub fn can_show(&self, dir: &Path) -> bool {
        is_bin(dir) || dir.is_dir()
    }

    /// What a pane on `dir` lists. The Recycle Bin comes from memory, and is
    /// read again behind the window.
    pub fn read_place(&mut self, dir: &Path) -> io::Result<Vec<Entry>> {
        if is_bin(dir) {
            self.special.bin.stale = true;
            return Ok(self.special.bin.entries());
        }
        files::read_dir(dir)
    }

    /// Why nothing can be put into the folder of the pane with the keys, when
    /// it is not a folder on disk.
    pub fn place_refuses(&self) -> Option<&'static str> {
        self.in_bin()
            .then_some("Nothing can be put into the Recycle Bin from here. Delete it where it is.")
    }

    /// Whether the pane with the keys is somewhere with no folders to look
    /// below, which it then says.
    pub fn nothing_below(&mut self) -> bool {
        let place = name(&self.tab().dir);
        if let Some(place) = place {
            self.notice = Some(format!("The {place} has no folders to look below.").into());
        }
        place.is_some()
    }

    /// Whether `action` can run where the pane with the keys is, for the
    /// places that have a say in it.
    pub fn place_allows(&self, action: Action) -> Option<bool> {
        let across = matches!(action, Action::CopyAcross | Action::MoveAcross);
        if across && self.other_dir().is_some_and(is_bin) {
            return Some(false);
        }
        if !self.in_bin() {
            return (action == Action::Restore).then_some(false);
        }
        let on_entry = self.tab().current().is_some();
        let free = !self.special.bin.busy && !self.deleting;
        Some(match action {
            Action::Restore | Action::Recycle | Action::DeleteForever => on_entry && free,
            Action::SelectAll | Action::Invert => on_entry,
            Action::Undo => return None,
            _ => false,
        })
    }

    /// The menu of a place that has its own.
    pub fn place_menu(&self) -> Option<Vec<Option<Action>>> {
        self.in_bin().then(|| BIN_MENU.to_vec())
    }

    /// What the list says while it has nothing to show.
    pub fn empty_message(&self, tab: &Tab) -> String {
        let bin = &self.special.bin;
        if !tab.filter.is_empty() {
            format!("Nothing here matches \u{201c}{}\u{201d}.", tab.filter)
        } else if !is_bin(&tab.dir) {
            "This folder is empty.".to_string()
        } else if let Some(error) = &bin.error {
            format!("The Recycle Bin could not be read: {error}")
        } else if bin.read {
            "The Recycle Bin is empty.".to_string()
        } else {
            "Reading the Recycle Bin\u{2026}".to_string()
        }
    }

    /// Opens the Recycle Bin in the pane with the keys, or goes back to
    /// where that pane was.
    pub fn toggle_bin(&mut self) {
        self.mode = crate::app::Mode::Browse;
        if self.in_bin() {
            self.go_back();
        } else {
            self.navigate(bin(), None);
        }
    }

    /// Run before every frame: reads the Recycle Bin again when it may have
    /// changed. The list is read only while a pane shows it, and how much it
    /// holds always, for the rail.
    pub fn sync_special(&mut self, cx: &mut Context<Self>) {
        let bin = &mut self.special.bin;
        if bin.reading || (bin.asked && !bin.stale) {
            return;
        }
        bin.reading = true;
        bin.asked = true;
        bin.stale = false;
        let mut shown = false;
        Self::each_pane(&mut self.tabs, |tab| shown |= is_bin(&tab.dir));
        cx.spawn(async move |this, cx| {
            let (total, listed) = cx
                .background_spawn(async move {
                    let listed = shown.then(recycle::list);
                    (recycle::total(), listed)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.special.bin.reading = false;
                this.special.bin.total = total.or(this.special.bin.total);
                match listed {
                    Some(Ok(items)) => this.take_bin(items),
                    Some(Err(error)) => {
                        this.special.bin.error = Some(error.into());
                        this.special.bin.read = true;
                    }
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Takes in a fresh reading of the Recycle Bin, in every pane that shows
    /// it. Each cursor stays on its item.
    fn take_bin(&mut self, items: Vec<recycle::Item>) {
        let bin = &mut self.special.bin;
        bin.by_id = items
            .iter()
            .enumerate()
            .map(|(index, item)| (item.id.clone(), index))
            .collect();
        bin.items = Rc::new(items);
        bin.read = true;
        bin.error = None;
        let entries = Rc::new(bin.entries());
        let measured = &self.sizes;
        let show_hidden = self.show_hidden;
        let order = (self.sort, self.sort_descending);
        Self::each_pane(&mut self.tabs, |tab| {
            if !is_bin(&tab.dir) {
                return;
            }
            let keep = tab.cursor_path();
            let before = tab.cursor;
            tab.entries = entries.clone();
            tab.error = None;
            tab.selected
                .retain(|path| entries.iter().any(|entry| &entry.path == path));
            Self::fill_sizes(tab, None, measured);
            tab.apply_filter(show_hidden, order);
            if let Some(keep) = keep {
                tab.put_cursor_on(&keep);
            }
            // The list keeps how far it is scrolled, and the item with the
            // cursor may now be somewhere else in it.
            if tab.cursor != before {
                tab.show_cursor();
            }
        });
        if self.in_bin() {
            self.refresh_preview();
        }
    }

    /// The items of the bin among what is selected, or under the cursor.
    fn bin_targets(&self) -> Vec<recycle::Item> {
        let bin = &self.special.bin;
        let tab = self.tab();
        let under_cursor = tab.current().map(|entry| &entry.path);
        let chosen: Vec<&PathBuf> = if tab.selected.is_empty() {
            under_cursor.into_iter().collect()
        } else {
            tab.entries
                .iter()
                .map(|entry| &entry.path)
                .filter(|path| tab.selected.contains(*path))
                .collect()
        };
        chosen
            .into_iter()
            .filter_map(|id| bin.item(id).cloned())
            .collect()
    }

    /// Puts what is selected in the Recycle Bin back where it was deleted
    /// from, in the background.
    pub fn restore_from_bin(&mut self, cx: &mut Context<Self>) {
        let items = self.bin_targets();
        if items.is_empty() || self.special.bin.busy {
            return;
        }
        self.special.bin.busy = true;
        self.notice = Some("Restoring\u{2026}".into());
        cx.spawn(async move |this, cx| {
            let restored = cx
                .background_spawn(async move { recycle::restore(&items) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.special.bin.busy = false;
                this.special.bin.stale = true;
                this.notice = Some(restore_notice(&restored).into());
                let back = restored.back.into_iter().map(|(_, path)| path).collect();
                this.files_appeared(back, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Deletes items of the Recycle Bin for good, after the dialog asked.
    pub fn purge_bin(&mut self, ids: Vec<PathBuf>, cx: &mut Context<Self>) {
        let items: Vec<recycle::Item> = ids
            .iter()
            .filter_map(|id| self.special.bin.item(id).cloned())
            .collect();
        if items.is_empty() || self.deleting {
            return;
        }
        self.release_media();
        self.deleting = true;
        self.notice = Some("Deleting\u{2026}".into());
        let started = SystemTime::now();
        cx.spawn(async move |this, cx| {
            let (items, gone, failure) = cx
                .background_spawn(async move {
                    let (gone, failure) = recycle::purge(&items);
                    (items, gone, failure)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.deleting = false;
                this.special.bin.stale = true;
                let logged: Vec<deleted::Item> = items
                    .iter()
                    .filter(|item| gone.contains(&item.id))
                    .map(|item| deleted::Item {
                        path: item.original(),
                        size: item.size,
                        is_dir: item.is_dir,
                    })
                    .collect();
                let freed: u64 = logged.iter().map(|item| item.size).sum();
                this.notice = Some(
                    match failure {
                        Some(reason) if gone.is_empty() => {
                            format!("Nothing was deleted: {reason}")
                        }
                        Some(reason) => format!(
                            "Deleted {} of {}. The rest stayed: {reason}",
                            gone.len(),
                            files::plural(items.len() as u64, "item", "items")
                        ),
                        None => format!(
                            "Deleted {}, {}, for good.",
                            files::plural(gone.len() as u64, "item", "items"),
                            files::format_size(freed)
                        ),
                    }
                    .into(),
                );
                this.log_deletion(started, true, logged, cx);
                this.refresh_drives();
                cx.notify();
            });
        })
        .detach();
    }
}

fn restore_notice(restored: &recycle::Restored) -> String {
    let mut parts = Vec::new();
    let back = restored.back.len() as u64;
    if back > 0 {
        parts.push(format!(
            "Restored {}.",
            files::plural(back, "item", "items")
        ));
    }
    if restored.taken > 0 {
        parts.push(format!(
            "{} stayed in the Recycle Bin: something has {} where {}.",
            files::plural(restored.taken as u64, "item", "items"),
            if restored.taken == 1 {
                "its name"
            } else {
                "their names"
            },
            if restored.taken == 1 {
                "it was"
            } else {
                "they were"
            },
        ));
    }
    match restored.failures.as_slice() {
        [] => {}
        [(name, reason)] => parts.push(format!("{name} could not go back: {reason}")),
        [(_, reason), ..] => parts.push(format!(
            "{} items could not go back. First problem: {reason}",
            restored.failures.len()
        )),
    }
    if parts.is_empty() {
        parts.push("Nothing was restored.".to_string());
    }
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bin_is_a_place_of_its_own() {
        assert!(is_bin(&bin()));
        assert!(is_bin(Path::new("shell:recyclebinfolder")));
        assert!(!is_bin(Path::new(r"C:\$Recycle.Bin")));
        assert_eq!(parent(&bin()), None);
        assert_eq!(
            parent(Path::new(r"C:\demo\notes")),
            Some(Path::new(r"C:\demo"))
        );
        assert_eq!(crumbs(&bin()), [("Recycle Bin".to_string(), bin())]);
        assert_eq!(crumbs(Path::new(r"C:\demo")).len(), 2);
    }

    #[test]
    fn what_went_back_and_what_stayed_is_said_in_one_line() {
        let mut restored = recycle::Restored::default();
        assert_eq!(restore_notice(&restored), "Nothing was restored.");
        restored
            .back
            .push((PathBuf::from("id"), PathBuf::from("notes.txt")));
        restored.taken = 2;
        assert_eq!(
            restore_notice(&restored),
            "Restored 1 item. 2 items stayed in the Recycle Bin: something has their names where they were."
        );
    }

    #[test]
    fn items_list_with_folders_first_and_the_date_they_were_deleted() {
        let item = |name: &str, is_dir: bool, size: u64| recycle::Item {
            id: PathBuf::from(format!(r"C:\$Recycle.Bin\S-1\$R{name}")),
            name: name.to_string(),
            from: PathBuf::from(r"C:\demo"),
            deleted: SystemTime::UNIX_EPOCH,
            is_dir,
            size,
        };
        let bin = Bin {
            items: Rc::new(vec![
                item("b.txt", false, 5),
                item("album", true, 900),
                item("a.txt", false, 7),
            ]),
            ..Bin::default()
        };
        let entries = bin.entries();
        let names: Vec<&str> = entries.iter().map(|entry| &*entry.name).collect();
        assert_eq!(names, ["album", "a.txt", "b.txt"]);
        assert_eq!(entries[0].size, 900);
        assert_eq!(entries[0].modified, Some(SystemTime::UNIX_EPOCH));
    }
}
