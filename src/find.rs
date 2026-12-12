//! Finding a file by name in what a scan measured: the search itself, and
//! the list that shows what it found as the user types.

use std::{cmp::Reverse, path::PathBuf, sync::Arc, time::SystemTime};

use gpui::{AppContext as _, Context, ScrollStrategy, UniformListScrollHandle};
use rayon::prelude::*;

use crate::{
    app::{Estiba, Mode},
    lang::{t, tf},
    places,
    query::Query,
    scan::Scan,
    theme::Category,
};

/// How many of the best answers the list holds.
pub const SHOWN_MAX: usize = 500;

pub struct Hit {
    pub path: PathBuf,
    pub name: Arc<str>,
    pub size: u64,
    pub is_dir: bool,
    pub category: Category,
}

#[derive(Default)]
pub struct Found {
    /// The best answers, the closest name first.
    pub hits: Vec<Hit>,
    /// How many answered in all.
    pub total: usize,
}

/// What in `scan` answers `text`, which reads as a filter of disk usage
/// does, except that every word has to be in the name itself: a folder
/// does not bring in all that is inside it. A name that starts with the
/// first word comes before one that only contains it, a short name before
/// a long one, and with no word at all the largest comes first.
pub fn search(scan: &Scan, text: &str, now: SystemTime, limit: usize) -> Found {
    let query = Query::parse(text);
    if query.is_empty() {
        return Found::default();
    }
    let first = query.first_word();
    let mut found: Vec<(bool, u32, Reverse<u64>, u32)> = scan
        .nodes
        .par_iter()
        .enumerate()
        .skip(1)
        .filter_map(|(index, node)| {
            if node.is_dir && query.asks_for_a_kind() {
                return None;
            }
            if !query.accepts(&node.name, node.size, node.modified, now, 0)
                || !scan.is_attached(index as u32)
            {
                return None;
            }
            let (later, length) = match first {
                Some(word) => {
                    let mut name = node.name.chars().flat_map(char::to_lowercase);
                    let starts = word.chars().all(|ch| name.next() == Some(ch));
                    (!starts, node.name.chars().count() as u32)
                }
                None => (false, 0),
            };
            Some((later, length, Reverse(node.size), index as u32))
        })
        .collect();
    let total = found.len();
    if total > limit {
        found.select_nth_unstable(limit);
        found.truncate(limit);
    }
    found.sort_unstable();
    let hits = found
        .into_iter()
        .map(|(_, _, _, index)| {
            let node = scan.node(index);
            Hit {
                path: scan.path_of(index),
                name: node.name.clone(),
                size: node.size,
                is_dir: node.is_dir,
                category: node.category,
            }
        })
        .collect();
    Found { hits, total }
}

/// The list of what was found, open over the window.
pub struct FindList {
    /// What was typed. The caret stays at its end.
    pub query: String,
    pub found: Found,
    pub cursor: usize,
    pub scroll: UniformListScrollHandle,
    /// The text `found` answers, and the scan it was looked for in.
    answers: Option<(String, u64)>,
    searching: bool,
}

impl FindList {
    /// Whether `found` is what the text as it stands now finds.
    pub fn is_answered(&self) -> bool {
        self.answers
            .as_ref()
            .is_some_and(|(text, _)| *text == self.query)
    }
}

impl Estiba {
    pub fn toggle_find(&mut self) {
        self.find = match self.find {
            Some(_) => None,
            None => Some(FindList {
                query: String::new(),
                found: Found::default(),
                cursor: 0,
                scroll: UniformListScrollHandle::new(),
                answers: None,
                searching: false,
            }),
        };
        self.menu = None;
        self.input = None;
        self.queue_panel = None;
        self.updates.panel = None;
        self.settings_dialog = None;
        self.places.list = None;
        self.palette = None;
    }

    /// The drive or folder a scan would have to measure for the open folder
    /// to be found in it.
    pub fn place_to_find_in(&self) -> PathBuf {
        let folder = &self.tab().dir;
        folder
            .ancestors()
            .last()
            .unwrap_or(folder.as_path())
            .to_path_buf()
    }

    /// Run before every frame: looks again when what was typed changed, or
    /// the scan did. One look runs at a time, so that typing fast or a scan
    /// that is still filling up does not pile them up.
    pub fn sync_find(&mut self, cx: &mut Context<Self>) {
        let generation = self.scan_generation;
        let Some(list) = &mut self.find else {
            return;
        };
        let current = list
            .answers
            .as_ref()
            .is_some_and(|(text, scan)| *text == list.query && *scan == generation);
        if list.searching || current {
            return;
        }
        let text = list.query.clone();
        let Some(scan) = self.scan.clone().filter(|_| !text.trim().is_empty()) else {
            list.found = Found::default();
            list.cursor = 0;
            list.answers = Some((text, generation));
            return;
        };
        list.searching = true;
        cx.spawn(async move |this, cx| {
            let asked = text.clone();
            let found = cx
                .background_spawn(
                    async move { search(&scan, &asked, SystemTime::now(), SHOWN_MAX) },
                )
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(list) = &mut this.find else {
                    return;
                };
                let same_text = list
                    .answers
                    .as_ref()
                    .is_some_and(|(before, _)| *before == text);
                list.cursor = if same_text {
                    list.cursor.min(found.hits.len().saturating_sub(1))
                } else {
                    0
                };
                list.scroll.scroll_to_item(list.cursor, ScrollStrategy::Top);
                list.found = found;
                list.answers = Some((text, generation));
                list.searching = false;
                cx.notify();
            });
        })
        .detach();
    }

    /// Shows what was found in its folder, with the cursor on it. A hidden
    /// file would not be in the list, so hidden files show from then on.
    pub fn show_found(&mut self, index: usize) {
        let Some(hit) = self
            .find
            .as_ref()
            .and_then(|list| list.found.hits.get(index))
        else {
            return;
        };
        let path = hit.path.clone();
        let name = hit.name.clone();
        self.find = None;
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
        self.notice = Some(tf!("{} is no longer there.", name).into());
    }

    /// The keys of the list. The arrows and the page keys move, and
    /// anything that types changes what is looked for.
    pub fn find_key(
        &mut self,
        key: &str,
        typed: Option<&str>,
        control: bool,
        plain: bool,
        cx: &mut Context<Self>,
    ) {
        let nothing_scanned = self.choosing_scan();
        let Some(list) = &mut self.find else {
            return;
        };
        let last = list.found.hits.len().saturating_sub(1);
        let cursor = list.cursor;
        let before = list.query.len();
        match key {
            "escape" => self.find = None,
            "p" if control => self.find = None,
            "down" => list.cursor = (cursor + 1).min(last),
            "up" => list.cursor = cursor.saturating_sub(1),
            "pagedown" => list.cursor = (cursor + 10).min(last),
            "pageup" => list.cursor = cursor.saturating_sub(10),
            "home" => list.cursor = 0,
            "end" => list.cursor = last,
            "enter" if nothing_scanned => {
                let place = self.place_to_find_in();
                self.start_scan(place, cx);
            }
            "enter" => self.show_found(cursor),
            "backspace" if control => {
                let kept = list.query.trim_end();
                let cut = kept.rfind(' ').map_or(0, |space| space + 1);
                list.query.truncate(cut);
            }
            "backspace" => {
                list.query.pop();
            }
            "v" if control => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    list.query.push_str(text.lines().next().unwrap_or(""));
                }
            }
            _ => {
                if plain
                    && let Some(typed) = typed
                    && !typed.chars().any(char::is_control)
                {
                    list.query.push_str(typed);
                }
            }
        }
        let Some(list) = &mut self.find else {
            return;
        };
        if list.query.len() != before {
            list.cursor = 0;
        }
        list.scroll.scroll_to_item(list.cursor, ScrollStrategy::Top);
    }
}

/// What the list says it looks in: the scanned place, by the end of its path.
pub fn place_name(scan: &Scan) -> String {
    if scan.covers_several() {
        t("all drives").to_string()
    } else {
        places::tail(&scan.root.display().to_string(), 40)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn names(found: &Found) -> Vec<&str> {
        found.hits.iter().map(|hit| &*hit.name).collect()
    }

    #[test]
    fn a_name_is_found_wherever_it_is_and_the_closest_comes_first() {
        let root = std::env::temp_dir().join(format!("estiba-find-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Reports/2024")).unwrap();
        fs::create_dir_all(root.join("deep/down/here")).unwrap();
        fs::write(root.join("Reports/2024/annual report.pdf"), vec![0; 300]).unwrap();
        fs::write(root.join("Reports/2024/notes.txt"), vec![0; 10]).unwrap();
        fs::write(root.join("deep/down/here/REPORT.docx"), vec![0; 20]).unwrap();
        fs::write(root.join("deep/down/big.bin"), vec![0; 5000]).unwrap();
        let scan = crate::scan::scan(&root, &Default::default()).unwrap();
        let now = SystemTime::now();

        // Upper or lower case, at any depth. The folder is an answer too,
        // and what is inside it is not one for being inside it.
        let found = search(&scan, "report", now, 10);
        assert_eq!(
            names(&found),
            ["Reports", "REPORT.docx", "annual report.pdf"]
        );
        assert_eq!(found.total, 3);
        assert!(found.hits[1].path.ends_with("deep/down/here/REPORT.docx"));
        assert!(found.hits[0].is_dir);

        // Every word has to be in the name.
        assert_eq!(
            names(&search(&scan, "report annual", now, 10)),
            ["annual report.pdf"]
        );
        // A kind of file leaves folders out, and with no word the largest
        // comes first.
        assert_eq!(
            names(&search(&scan, ".pdf", now, 10)),
            ["annual report.pdf"]
        );
        let kinds = search(&scan, ".docx .bin", now, 1);
        assert_eq!(names(&kinds), ["big.bin"]);
        assert_eq!(kinds.total, 2);
        // Nothing typed finds nothing.
        assert_eq!(search(&scan, "  ", now, 10).total, 0);

        // What was deleted since is not found.
        let mut scan = scan;
        let gone = scan.find(&root.join("deep")).unwrap();
        scan.remove(gone);
        assert_eq!(
            names(&search(&scan, "report", now, 10)),
            ["Reports", "annual report.pdf"]
        );
        let _ = fs::remove_dir_all(&root);
    }
}
