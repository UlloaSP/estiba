//! What the folders in a file list hold when no scan covers them: measured
//! in the background one after another, kept for the next visit, and
//! measured again when something below them changes.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use gpui::{AppContext as _, Context};

use crate::{
    app::{Estiba, Mode, Tab},
    scan,
    watch::Inside,
};

/// The lists take in what was measured this often, not once per folder: a
/// folder of thousands would otherwise be put in order thousands of times.
const BATCH: Duration = Duration::from_millis(120);
/// A folder that keeps changing is measured again no sooner than this after
/// the last time, and no sooner than this many times what measuring it took.
const REST: Duration = Duration::from_secs(5);
const REST_COSTS: u32 = 20;
/// How long a size is taken as it is when its folder comes back on show.
const FRESH: Duration = Duration::from_secs(30);
/// With more sizes kept than this, the ones out of sight are let go.
const KEPT_MAX: usize = 20_000;

struct Weighed {
    bytes: u64,
    at: Instant,
    cost: Duration,
}

struct Stale {
    since: Instant,
    due: Instant,
}

/// One folder as a job measured it: what it holds, when the job began on
/// it, and how long that took.
type Measured = (PathBuf, u64, Instant, Duration);

#[derive(Default)]
pub struct Sizes {
    known: HashMap<PathBuf, Weighed>,
    /// The folders to measure again, and the moment each may be.
    stale: HashMap<PathBuf, Stale>,
    /// The folder whose folders are being measured, and what stops that.
    running: Option<(PathBuf, Arc<AtomicBool>)>,
    /// The folders that were on show the last time this looked.
    shown: Vec<PathBuf>,
    /// A look is already set for the moment the next folder is due.
    waiting: bool,
}

impl Sizes {
    pub fn of(&self, folder: &Path) -> Option<u64> {
        self.known.get(folder).map(|weighed| weighed.bytes)
    }

    /// Has a folder measured again, no sooner than `due`. One that was never
    /// measured is not known to be on show anywhere. Says whether this
    /// brought its turn forward.
    fn mark(&mut self, folder: &Path, now: Instant, due: Instant) -> bool {
        if !self.known.contains_key(folder) {
            return false;
        }
        match self.stale.get_mut(folder) {
            Some(stale) if stale.due <= due => {
                stale.since = now;
                false
            }
            Some(stale) => {
                *stale = Stale { since: now, due };
                true
            }
            None => {
                self.stale
                    .insert(folder.to_path_buf(), Stale { since: now, due });
                true
            }
        }
    }

    /// The same for a folder that something else is changing, which gets a
    /// rest between two measurements.
    fn mark_rested(&mut self, folder: &Path, now: Instant) -> bool {
        let Some(weighed) = self.known.get(folder) else {
            return false;
        };
        let due = weighed.at + REST.max(weighed.cost * REST_COSTS);
        self.mark(folder, now, due.max(now))
    }

    fn take_in(&mut self, measured: Vec<Measured>) {
        for (folder, bytes, began, cost) in measured {
            // A change heard while the folder was being measured may not be
            // in the number.
            if self
                .stale
                .get(&folder)
                .is_some_and(|stale| stale.since <= began)
            {
                self.stale.remove(&folder);
            }
            let at = began + cost;
            self.known.insert(folder, Weighed { bytes, at, cost });
        }
        if self.known.len() > KEPT_MAX {
            let shown = &self.shown;
            self.known.retain(|folder, _| {
                folder
                    .parent()
                    .is_some_and(|parent| shown.iter().any(|shown| shown == parent))
            });
            let known = &self.known;
            self.stale.retain(|folder, _| known.contains_key(folder));
        }
    }
}

impl Estiba {
    /// Whether folders of this pane are still waiting for their size.
    pub fn measuring(&self, tab: &Tab) -> bool {
        self.scanning.is_none()
            && tab
                .entries
                .iter()
                .zip(&tab.sizes)
                .any(|(entry, size)| entry.is_dir && size.is_none())
    }

    /// Run before every frame: measures the folders on show that have no
    /// size yet, and the ones whose size is out of date. One pane at a time,
    /// the one with the keys first, and nothing while a scan has the disk.
    pub fn sync_sizes(&mut self, cx: &mut Context<Self>) {
        let idle = self.mode != Mode::Browse || self.scanning.is_some();
        let tab = &self.tabs[self.active];
        let panes: Vec<&Tab> = std::iter::once(tab)
            .chain(tab.other.as_deref())
            .filter(|_| !idle)
            .collect();
        let shown: Vec<PathBuf> = panes.iter().map(|pane| pane.dir.clone()).collect();
        let sizes = &mut self.sizes;
        if let Some((folder, cancel)) = &sizes.running
            && !shown.contains(folder)
        {
            cancel.store(true, Ordering::Relaxed);
            sizes.running = None;
        }

        let now = Instant::now();
        for pane in &panes {
            if sizes.shown.contains(&pane.dir) {
                continue;
            }
            // Nobody listened below these folders while they were away.
            for entry in pane.entries.iter().filter(|entry| entry.is_dir) {
                let old = |weighed: &Weighed| now.duration_since(weighed.at) > FRESH;
                if sizes.known.get(&entry.path).is_some_and(old) {
                    sizes.mark(&entry.path, now, now);
                }
            }
        }
        sizes.shown = shown;
        if sizes.running.is_some() {
            return;
        }

        let mut next: Option<Instant> = None;
        let mut job = None;
        for pane in &panes {
            let mut wanted: Vec<PathBuf> = Vec::new();
            let mut taken = vec![false; pane.entries.len()];
            // From the top of the list as it is drawn, then what it hides.
            for index in pane.view.iter().copied().chain(0..pane.entries.len()) {
                let entry = &pane.entries[index];
                let unknown = pane.sizes.get(index).is_some_and(Option::is_none);
                if entry.is_dir && unknown && !std::mem::replace(&mut taken[index], true) {
                    wanted.push(entry.path.clone());
                }
            }

            let here = |folder: &Path| folder.parent() == Some(pane.dir.as_path());
            let mut due: Vec<PathBuf> = Vec::new();
            for (folder, stale) in sizes.stale.iter().filter(|(folder, _)| here(folder)) {
                if stale.due <= now {
                    due.push(folder.clone());
                } else {
                    next = Some(next.map_or(stale.due, |next| next.min(stale.due)));
                }
            }
            if !due.is_empty() {
                // A scan that covers the pane has their sizes, and keeps
                // them right itself.
                let covered = self
                    .scan
                    .as_ref()
                    .is_some_and(|scan| scan.find(&pane.dir).is_some());
                for folder in due {
                    let listed = |entry: &crate::files::Entry| entry.is_dir && entry.path == folder;
                    if covered || !pane.entries.iter().any(listed) {
                        sizes.stale.remove(&folder);
                    } else if !wanted.contains(&folder) {
                        wanted.push(folder);
                    }
                }
            }
            if !wanted.is_empty() {
                job = Some((pane.dir.clone(), wanted));
                break;
            }
        }

        if let Some((folder, wanted)) = job {
            self.measure_folders(folder, wanted, cx);
        } else if let Some(due) = next
            && !sizes.waiting
        {
            sizes.waiting = true;
            cx.spawn(async move |this, cx| {
                let wait = due.saturating_duration_since(Instant::now());
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |this, cx| {
                    this.sizes.waiting = false;
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn measure_folders(&mut self, folder: PathBuf, wanted: Vec<PathBuf>, cx: &mut Context<Self>) {
        let cancel = Arc::new(AtomicBool::new(false));
        self.sizes.running = Some((folder, cancel.clone()));
        cx.spawn(async move |this, cx| {
            let mut wanted = wanted.into_iter();
            loop {
                let stop = cancel.clone();
                let (measured, rest) = cx
                    .background_spawn(async move {
                        let batch = Instant::now();
                        let mut measured: Vec<Measured> = Vec::new();
                        while batch.elapsed() < BATCH
                            && let Some(folder) = wanted.next()
                        {
                            let began = Instant::now();
                            let Some(bytes) = scan::measure(&folder, &stop) else {
                                break;
                            };
                            measured.push((folder, bytes, began, began.elapsed()));
                        }
                        (measured, wanted)
                    })
                    .await;
                wanted = rest;
                let over = wanted.len() == 0 || cancel.load(Ordering::Relaxed);
                let taken = this.update(cx, |this, cx| {
                    this.sizes.take_in(measured);
                    let mine =
                        |(_, running): &(PathBuf, Arc<AtomicBool>)| Arc::ptr_eq(running, &cancel);
                    if over && this.sizes.running.as_ref().is_some_and(mine) {
                        this.sizes.running = None;
                    }
                    this.refresh_sizes();
                    cx.notify();
                });
                if over || taken.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Something changed below these folders, as Windows tells it.
    pub fn changed_inside(&mut self, inside: Inside, cx: &mut Context<Self>) {
        for folder in inside.folders.iter().chain(&inside.lost) {
            self.git.touched(folder);
        }
        let now = Instant::now();
        let sizes = &mut self.sizes;
        let mut news = false;
        for folder in &inside.folders {
            news |= sizes.mark_rested(folder, now);
        }
        for lost in &inside.lost {
            let below: Vec<PathBuf> = sizes
                .known
                .keys()
                .filter(|folder| folder.parent() == Some(lost.as_path()))
                .cloned()
                .collect();
            for folder in below {
                news |= sizes.mark_rested(&folder, now);
            }
        }
        if news {
            cx.notify();
        }
    }

    /// Estiba itself changed these paths: every folder above them holds
    /// something else now, and is measured again at once.
    pub fn sizes_touched<'a>(&mut self, paths: impl IntoIterator<Item = &'a PathBuf>) {
        let now = Instant::now();
        for path in paths {
            for folder in path.ancestors() {
                self.sizes.mark(folder, now, now);
            }
        }
    }

    /// Measures the folders of the panes on show again, as asked.
    pub fn measure_again(&mut self) {
        let now = Instant::now();
        let tab = &self.tabs[self.active];
        for pane in std::iter::once(tab).chain(tab.other.as_deref()) {
            for entry in pane.entries.iter().filter(|entry| entry.is_dir) {
                self.sizes.mark(&entry.path, now, now);
            }
        }
    }
}
