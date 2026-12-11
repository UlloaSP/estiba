//! A look through the folder of a pane and all below it, whose finds take
//! the place of the folder's own list: by name, by a line of text in the
//! files, or every file there is. The list stays a list, so what is found
//! is selected, marked, copied and previewed as anything else.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use gpui::{AppContext as _, Context};

use crate::{
    app::{Estiba, Input, InputKind, Mode, Tab},
    files::Entry,
    search::{self, Hit, Line, Progress, What},
    theme::Category,
};

/// How long the list waits for the first finds, and then for the next ones.
/// Each time, all of it is put in order again.
const FIRST_TAKE: Duration = Duration::from_millis(60);
const TAKE_EVERY: Duration = Duration::from_millis(250);

pub struct Sweep {
    pub what: What,
    pub progress: Arc<Progress>,
    pub running: bool,
    /// The line each file was found by, when the contents were looked
    /// through.
    pub lines: HashMap<PathBuf, Line>,
}

impl Drop for Sweep {
    fn drop(&mut self) {
        self.progress.stop.store(true, Ordering::Relaxed);
    }
}

fn entry_of(hit: Hit) -> (Entry, Option<Line>) {
    let entry = Entry {
        category: if hit.is_dir {
            Category::Other
        } else {
            Category::from_name(&hit.name)
        },
        name: hit.name.into(),
        path: hit.path,
        is_dir: hit.is_dir,
        size: hit.size,
        modified: hit.modified,
        hidden: hit.hidden,
        cloud: hit.cloud,
    };
    (entry, hit.line)
}

/// The path of `path` after what was renamed or moved, when it was.
fn moved(path: &Path, renamed: &[(PathBuf, PathBuf)]) -> Option<PathBuf> {
    renamed.iter().find_map(|(from, to)| {
        let rest = path.strip_prefix(from).ok()?;
        Some(if rest.as_os_str().is_empty() {
            to.clone()
        } else {
            to.join(rest)
        })
    })
}

impl Tab {
    /// Takes out of what was found what is gone, and gives what was renamed
    /// its new name, without looking through the folder again.
    pub(crate) fn sweep_changed(&mut self, gone: &[PathBuf], renamed: &[(PathBuf, PathBuf)]) {
        let Some(sweep) = &mut self.sweep else {
            return;
        };
        if gone.is_empty() && renamed.is_empty() {
            return;
        }
        // A rename comes as gone under the old name too, so what was
        // renamed is followed first and no longer looks gone after that.
        let entries = Rc::make_mut(&mut self.entries);
        for entry in entries.iter_mut() {
            let Some(path) = moved(&entry.path, renamed) else {
                continue;
            };
            if let Some(line) = sweep.lines.remove(&entry.path) {
                sweep.lines.insert(path.clone(), line);
            }
            if let Some(name) = path.file_name() {
                let name = name.to_string_lossy().into_owned();
                if !entry.is_dir {
                    entry.category = Category::from_name(&name);
                }
                entry.name = name.into();
            }
            entry.path = path;
        }
        let gone: HashSet<&Path> = gone.iter().map(PathBuf::as_path).collect();
        let dir = &self.dir;
        let stays = |path: &Path| {
            path.starts_with(dir) && !path.ancestors().any(|above| gone.contains(above))
        };
        entries.retain(|entry| stays(&entry.path));
        sweep.lines.retain(|path, _| stays(path));
    }
}

impl Estiba {
    /// Opens the field where what to look for is typed, with what was
    /// looked for last ready to be typed over.
    pub fn edit_search(&mut self) {
        self.mode = Mode::Browse;
        if self.nothing_below() {
            return;
        }
        let (text, contents) = match self.tab().sweep.as_ref().map(|sweep| &sweep.what) {
            Some(What::Names(text)) => (text.clone(), false),
            Some(What::Contents(text)) => (text.clone(), true),
            _ => (String::new(), self.search_contents),
        };
        self.search_contents = contents;
        let caret = text.len();
        self.input = Some(Input::selected(InputKind::Search, text, caret));
    }

    /// Whether the field is open where what to look for is typed.
    pub fn typing_search(&self) -> bool {
        self.input
            .as_ref()
            .is_some_and(|input| input.kind == InputKind::Search)
    }

    /// Looks by name, or in the contents of the files. Said while a look in
    /// the other is on show, it looks again for the same text.
    pub fn set_search_contents(&mut self, contents: bool, cx: &mut Context<Self>) {
        self.search_contents = contents;
        if self.typing_search() {
            return;
        }
        let again = match self.tab().sweep.as_ref().map(|sweep| &sweep.what) {
            Some(What::Names(text)) if contents => What::Contents(text.clone()),
            Some(What::Contents(text)) if !contents => What::Names(text.clone()),
            _ => return,
        };
        self.sweep(again, cx);
    }

    /// Looks through the open folder and all below it, and shows what it
    /// finds in place of the folder's list.
    pub fn sweep(&mut self, what: What, cx: &mut Context<Self>) {
        if what.is_empty() || self.nothing_below() {
            return;
        }
        let with_hidden = self.show_hidden;
        let progress = Arc::new(Progress::default());
        let tab = self.tab_mut();
        let root = tab.dir.clone();
        tab.sweep = Some(Sweep {
            what: what.clone(),
            progress: progress.clone(),
            running: true,
            lines: HashMap::new(),
        });
        tab.entries = Rc::new(Vec::new());
        tab.view.clear();
        tab.sizes.clear();
        tab.folder_total = 0;
        tab.cursor = 0;
        tab.selected.clear();
        tab.filter.clear();
        tab.error = None;
        self.refresh_preview();

        let done = Arc::new(AtomicBool::new(false));
        let (worker, finished) = (progress.clone(), done.clone());
        cx.background_spawn(async move {
            search::run(&root, &what, with_hidden, &worker);
            finished.store(true, Ordering::Relaxed);
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let mut wait = FIRST_TAKE;
            loop {
                cx.background_executor().timer(wait).await;
                wait = TAKE_EVERY;
                // Read before the finds are taken, so that none is left
                // behind by a look that ends in between.
                let finished = done.load(Ordering::Relaxed);
                let hits = progress.take_found();
                let on_show = this
                    .update(cx, |this, cx| {
                        cx.notify();
                        this.take_found(&progress, hits, finished)
                    })
                    .unwrap_or(false);
                if finished || !on_show {
                    break;
                }
            }
        })
        .detach();
    }

    /// Adds what a look found since the last time to the list of its pane.
    /// False when no pane shows that look any more.
    fn take_found(&mut self, progress: &Arc<Progress>, hits: Vec<Hit>, finished: bool) -> bool {
        let show_hidden = self.show_hidden;
        let order = (self.sort, self.sort_descending);
        let scan = self.settled_scan();
        let under_cursor = |tab: &Tab| tab.current().map(|entry| entry.path.clone());
        let before = under_cursor(self.tab());
        let measured = &self.sizes;
        let mut hits = Some(hits);
        let mut on_show = false;
        Self::each_pane(&mut self.tabs, |tab| {
            let Some(sweep) = &mut tab.sweep else {
                return;
            };
            if !Arc::ptr_eq(&sweep.progress, progress) {
                return;
            }
            on_show = true;
            sweep.running = !finished;
            let hits = hits.take().unwrap_or_default();
            if hits.is_empty() {
                return;
            }
            let keep = under_cursor(tab);
            let entries = Rc::make_mut(&mut tab.entries);
            for hit in hits {
                let (entry, line) = entry_of(hit);
                if let Some(line) = line
                    && let Some(sweep) = &mut tab.sweep
                {
                    sweep.lines.insert(entry.path.clone(), line);
                }
                entries.push(entry);
            }
            Self::fill_sizes(tab, scan.as_deref(), measured);
            tab.apply_filter(show_hidden, order);
            if let Some(keep) = keep {
                tab.put_cursor_on(&keep);
            }
        });
        if under_cursor(self.tab()) != before {
            self.refresh_preview();
        }
        on_show
    }

    /// Looks again for what is on show, as F5 reads a folder again.
    pub fn sweep_again(&mut self, cx: &mut Context<Self>) {
        if let Some(what) = self.tab().sweep.as_ref().map(|sweep| sweep.what.clone()) {
            self.sweep(what, cx);
        }
    }

    /// Every file below the open folder in one list, or the folder again.
    pub fn toggle_flat(&mut self, cx: &mut Context<Self>) {
        self.mode = Mode::Browse;
        let flat = |sweep: &Sweep| sweep.what == What::Everything;
        if self.tab().sweep.as_ref().is_some_and(flat) {
            self.end_sweep(None);
        } else {
            self.input = None;
            self.sweep(What::Everything, cx);
        }
    }

    /// Puts the folder's own list back, with the cursor on `select` when it
    /// is in it.
    pub fn end_sweep(&mut self, select: Option<PathBuf>) {
        let tab = self.tab_mut();
        if tab.sweep.take().is_none() {
            return;
        }
        tab.filter.clear();
        tab.selected.clear();
        tab.cursor = 0;
        tab.entries = Rc::new(Vec::new());
        tab.view.clear();
        self.reload_tab(select);
    }

    /// Opens the folder that what was found is in, with the cursor on it.
    pub fn show_in_its_folder(&mut self) {
        let Some(path) = self.tab().current().map(|entry| entry.path.clone()) else {
            return;
        };
        match path.parent() {
            Some(parent) if parent != self.tab().dir => {
                self.navigate(parent.to_path_buf(), Some(path));
            }
            _ => self.end_sweep(Some(path)),
        }
    }
}

/// The folder what was found is in, from the folder that was looked through:
/// empty for what is right in it.
pub fn found_in(dir: &Path, entry: &Entry) -> String {
    entry
        .path
        .parent()
        .and_then(|parent| parent.strip_prefix(dir).ok())
        .map(|inside| inside.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str) -> Entry {
        let path = PathBuf::from(path);
        Entry {
            name: path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
                .into(),
            path,
            is_dir: false,
            size: 1,
            modified: None,
            hidden: false,
            cloud: false,
            category: Category::Other,
        }
    }

    #[test]
    fn what_was_found_follows_a_rename_and_loses_what_is_gone() {
        let mut tab = Tab::new(PathBuf::from(r"C:\a"));
        tab.sweep = Some(Sweep {
            what: What::Everything,
            progress: Arc::default(),
            running: false,
            lines: HashMap::new(),
        });
        tab.entries = Rc::new(vec![
            file(r"C:\a\one.txt"),
            file(r"C:\a\deep\two.txt"),
            file(r"C:\a\deep\three.txt"),
        ]);
        let names = |tab: &Tab| -> Vec<String> {
            tab.entries
                .iter()
                .map(|entry| entry.name.to_string())
                .collect()
        };

        // A rename says the old name is gone and the new one appeared.
        let (old, new) = (
            PathBuf::from(r"C:\a\one.txt"),
            PathBuf::from(r"C:\a\uno.md"),
        );
        tab.sweep_changed(std::slice::from_ref(&old), &[(old.clone(), new.clone())]);
        assert_eq!(names(&tab), ["uno.md", "two.txt", "three.txt"]);
        assert_eq!(tab.entries[0].path, new);

        // A folder that is renamed takes what is in it along.
        let renamed = [(PathBuf::from(r"C:\a\deep"), PathBuf::from(r"C:\a\down"))];
        tab.sweep_changed(&[], &renamed);
        assert_eq!(tab.entries[1].path, Path::new(r"C:\a\down\two.txt"));

        // A folder that is gone takes it away, and so does a move out of
        // the folder that was looked through.
        tab.sweep_changed(&[PathBuf::from(r"C:\a\down")], &[]);
        assert_eq!(names(&tab), ["uno.md"]);
        tab.sweep_changed(&[], &[(new, PathBuf::from(r"C:\b\uno.md"))]);
        assert!(tab.entries.is_empty());
    }
}
