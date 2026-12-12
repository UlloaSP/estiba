//! Two folders side by side: what only one of them has, what is newer in
//! one, and what would have to be copied to make them alike. The look
//! through both runs in the background, and the copying is the queue's.

use std::{
    collections::{BTreeMap, HashSet},
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};

use gpui::{AppContext, Context, ScrollStrategy, UniformListScrollHandle};
use rayon::prelude::*;

use crate::{
    app::{Estiba, Mode},
    files::Entry,
    lang::{t, tn},
    ops,
    theme::Category,
};

/// The most differences that are kept. Two folders this far apart are not
/// brought together a row at a time.
pub const MOST: usize = 50_000;
/// Some drives keep the time of a file to two seconds.
const SLACK: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    OnlyLeft,
    OnlyRight,
    LeftNewer,
    RightNewer,
    /// The same date and another size: neither is the newer one.
    Differs,
    /// A file on one side and a folder on the other.
    Clash,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Seen {
    /// Of a folder, everything in it.
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub is_dir: bool,
}

#[derive(Debug)]
pub struct Item {
    /// Where it is, from either folder.
    pub below: PathBuf,
    pub left: Option<Seen>,
    pub right: Option<Seen>,
    pub verdict: Verdict,
}

#[derive(Default)]
pub struct Progress {
    pub looked: AtomicU64,
    pub stop: AtomicBool,
}

#[derive(Default, Debug)]
pub struct Compared {
    /// What is not the same on both sides, in the order of its path.
    pub items: Vec<Item>,
    /// Files that are the same on both sides.
    pub same: u64,
    /// Links and junctions, which are left out as a copy leaves them out.
    pub links: u64,
    /// Folders that could not be read on one side.
    pub closed: u64,
    /// There were more differences than `MOST`.
    pub cut: bool,
}

/// Which way things are copied.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Way {
    /// Each side gets what it lacks and what is newer on the other.
    Both,
    /// The right gets everything that is different on the left.
    ToRight,
    ToLeft,
}

impl Way {
    pub const ALL: [Way; 3] = [Way::Both, Way::ToRight, Way::ToLeft];

    pub fn label(self) -> &'static str {
        match self {
            Way::Both => t("Both ways"),
            Way::ToRight => t("To the right"),
            Way::ToLeft => t("To the left"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Act {
    ToRight,
    ToLeft,
    Nothing,
}

/// What copying `way` does with a difference.
pub fn act(verdict: Verdict, way: Way) -> Act {
    match (way, verdict) {
        (_, Verdict::Clash) => Act::Nothing,
        (Way::Both, Verdict::OnlyLeft | Verdict::LeftNewer) => Act::ToRight,
        (Way::Both, Verdict::OnlyRight | Verdict::RightNewer) => Act::ToLeft,
        (Way::Both, Verdict::Differs) => Act::Nothing,
        (Way::ToRight, Verdict::OnlyRight) | (Way::ToLeft, Verdict::OnlyLeft) => Act::Nothing,
        (Way::ToRight, _) => Act::ToRight,
        (Way::ToLeft, _) => Act::ToLeft,
    }
}

struct Found {
    name: OsString,
    seen: Seen,
}

/// What is in a folder, by its name in lower case, and how many links.
fn read(folder: &Path) -> io::Result<(BTreeMap<String, Found>, u64)> {
    let mut found = BTreeMap::new();
    let mut links = 0;
    for item in fs::read_dir(folder)? {
        let Ok(item) = item else { continue };
        let Ok(meta) = item.metadata() else { continue };
        if meta.file_type().is_symlink() {
            links += 1;
            continue;
        }
        let name = item.file_name();
        found.insert(
            name.to_string_lossy().to_lowercase(),
            Found {
                name,
                seen: Seen {
                    size: meta.len(),
                    modified: meta.modified().ok(),
                    is_dir: meta.is_dir(),
                },
            },
        );
    }
    Ok((found, links))
}

/// The bytes in a folder, not following links.
fn weigh(folder: &Path, progress: &Progress) -> u64 {
    if progress.stop.load(Ordering::Relaxed) {
        return 0;
    }
    let Ok(items) = fs::read_dir(folder) else {
        return 0;
    };
    items
        .flatten()
        .map(|item| match item.metadata() {
            Ok(meta) if meta.file_type().is_symlink() => 0,
            Ok(meta) if meta.is_dir() => weigh(&item.path(), progress),
            Ok(meta) => meta.len(),
            Err(_) => 0,
        })
        .sum()
}

fn verdict(left: &Seen, right: &Seen) -> Option<Verdict> {
    if left.is_dir != right.is_dir {
        return Some(Verdict::Clash);
    }
    let apart = match (left.modified, right.modified) {
        (Some(left), Some(right)) if left > right + SLACK => Some(Verdict::LeftNewer),
        (Some(left), Some(right)) if right > left + SLACK => Some(Verdict::RightNewer),
        _ => None,
    };
    apart.or((left.size != right.size).then_some(Verdict::Differs))
}

fn walk(left: &Path, right: &Path, below: &Path, progress: &Progress) -> Compared {
    let mut compared = Compared::default();
    if progress.stop.load(Ordering::Relaxed) {
        return compared;
    }
    let (on_left, on_right) = (left.join(below), right.join(below));
    let (Ok((mut lefts, left_links)), Ok((mut rights, right_links))) =
        (read(&on_left), read(&on_right))
    else {
        compared.closed = 1;
        return compared;
    };
    compared.links = left_links + right_links;
    let names: Vec<String> = lefts
        .keys()
        .chain(rights.keys().filter(|name| !lefts.contains_key(*name)))
        .cloned()
        .collect();
    progress
        .looked
        .fetch_add(names.len() as u64, Ordering::Relaxed);

    let mut deeper = Vec::new();
    for name in names {
        let (one, other) = (lefts.remove(&name), rights.remove(&name));
        // A folder only one side has is one difference, with all it holds.
        let whole = |found: Found, folder: &Path| {
            let mut seen = found.seen;
            if seen.is_dir {
                seen.size = weigh(&folder.join(&found.name), progress);
            }
            (below.join(found.name), seen)
        };
        let item = match (one, other) {
            (Some(one), Some(other)) if one.seen.is_dir && other.seen.is_dir => {
                deeper.push(below.join(one.name));
                continue;
            }
            (Some(one), Some(other)) => match verdict(&one.seen, &other.seen) {
                Some(verdict) => Item {
                    below: below.join(one.name),
                    left: Some(one.seen),
                    right: Some(other.seen),
                    verdict,
                },
                None => {
                    compared.same += 1;
                    continue;
                }
            },
            (Some(one), None) => {
                let (below, seen) = whole(one, &on_left);
                Item {
                    below,
                    left: Some(seen),
                    right: None,
                    verdict: Verdict::OnlyLeft,
                }
            }
            (None, Some(other)) => {
                let (below, seen) = whole(other, &on_right);
                Item {
                    below,
                    left: None,
                    right: Some(seen),
                    verdict: Verdict::OnlyRight,
                }
            }
            (None, None) => continue,
        };
        compared.items.push(item);
    }

    let parts: Vec<Compared> = deeper
        .par_iter()
        .map(|below| walk(left, right, below, progress))
        .collect();
    for part in parts {
        compared.items.extend(part.items);
        compared.same += part.same;
        compared.links += part.links;
        compared.closed += part.closed;
    }
    compared
}

/// Looks through two folders and all below them for what differs. A file is
/// the same when its size is and its date is, to two seconds. Nothing is
/// read from inside a file.
pub fn compare(left: &Path, right: &Path, progress: &Progress) -> Compared {
    let mut compared = walk(left, right, Path::new(""), progress);
    compared
        .items
        .sort_by_cached_key(|item| item.below.to_string_lossy().to_lowercase());
    if compared.items.len() > MOST {
        compared.items.truncate(MOST);
        compared.cut = true;
    }
    compared
}

/// Why two folders cannot be compared, or `None` when they can.
pub fn problem(left: &Path, right: &Path) -> Option<&'static str> {
    if left == right {
        Some(t(
            "Both panes show the same folder. Open another one in one of them to compare.",
        ))
    } else if left.starts_with(right) || right.starts_with(left) {
        Some(t(
            "One of the folders is inside the other, so there is nothing to compare.",
        ))
    } else {
        None
    }
}

pub struct Comparison {
    pub left: PathBuf,
    pub right: PathBuf,
    pub progress: Arc<Progress>,
    /// `None` while the folders are looked through.
    pub compared: Option<Compared>,
    pub way: Way,
    /// The rows the user took out of the copy.
    pub left_out: HashSet<usize>,
    pub cursor: usize,
    pub scroll: UniformListScrollHandle,
}

impl Drop for Comparison {
    fn drop(&mut self) {
        self.progress.stop.store(true, Ordering::Relaxed);
    }
}

impl Comparison {
    pub fn items(&self) -> &[Item] {
        self.compared
            .as_ref()
            .map_or(&[], |compared| &compared.items)
    }

    /// What happens to a row as things stand.
    pub fn act_of(&self, index: usize) -> Act {
        match self.items().get(index) {
            Some(item) if !self.left_out.contains(&index) => act(item.verdict, self.way),
            _ => Act::Nothing,
        }
    }

    fn going(&self, to_right: bool) -> impl Iterator<Item = &Item> {
        let wanted = if to_right { Act::ToRight } else { Act::ToLeft };
        self.items()
            .iter()
            .enumerate()
            .filter(move |(index, _)| self.act_of(*index) == wanted)
            .map(|(_, item)| item)
    }

    /// How much goes one way: how many, their bytes, and how many of them
    /// take the place of a newer file.
    pub fn tally(&self, to_right: bool) -> (usize, u64, usize) {
        let newer_there = if to_right {
            Verdict::RightNewer
        } else {
            Verdict::LeftNewer
        };
        let mut tally = (0, 0, 0);
        for item in self.going(to_right) {
            let source = if to_right { item.left } else { item.right };
            tally.0 += 1;
            tally.1 += source.map_or(0, |seen| seen.size);
            tally.2 += usize::from(item.verdict == newer_there);
        }
        tally
    }

    /// What goes one way: each source with the folder it goes into.
    pub fn plan(&self, to_right: bool) -> Vec<(PathBuf, PathBuf)> {
        let (from, to) = if to_right {
            (&self.left, &self.right)
        } else {
            (&self.right, &self.left)
        };
        self.going(to_right)
            .map(|item| {
                let folder = match item.below.parent() {
                    Some(parent) => to.join(parent),
                    None => to.clone(),
                };
                (from.join(&item.below), folder)
            })
            .collect()
    }

    /// What only the side that is copied to has, and no copy touches.
    pub fn extras(&self) -> Vec<usize> {
        let extra = match self.way {
            Way::Both => return Vec::new(),
            Way::ToRight => Verdict::OnlyRight,
            Way::ToLeft => Verdict::OnlyLeft,
        };
        (0..self.items().len())
            .filter(|index| self.items()[*index].verdict == extra)
            .collect()
    }

    fn move_cursor(&mut self, to: usize) {
        self.cursor = to.min(self.items().len().saturating_sub(1));
        self.scroll
            .scroll_to_item(self.cursor, ScrollStrategy::Center);
    }
}

impl Estiba {
    /// The folders of the two panes, the one on the left first.
    fn panes_to_compare(&self) -> Option<(PathBuf, PathBuf)> {
        let tab = self.tab();
        let other = tab.other.as_ref()?;
        Some(if tab.other_on_left {
            (other.dir.clone(), tab.dir.clone())
        } else {
            (tab.dir.clone(), other.dir.clone())
        })
    }

    /// Opens the comparison of the two panes, or closes it.
    pub fn compare_panes(&mut self, cx: &mut Context<Self>) {
        if self.compare.take().is_some() {
            return;
        }
        if self.mode != Mode::Browse {
            return;
        }
        let Some((left, right)) = self.panes_to_compare() else {
            self.notice =
                Some(t("Open a second pane with F3: the folders of the two are compared.").into());
            return;
        };
        if crate::special::is_bin(&left) || crate::special::is_bin(&right) {
            self.notice = Some(t("The Recycle Bin is not a folder to compare with.").into());
            return;
        }
        if let Some(problem) = problem(&left, &right) {
            self.notice = Some(problem.into());
            return;
        }
        self.notice = None;
        self.menu = None;
        self.compare = Some(Comparison {
            left,
            right,
            progress: Arc::default(),
            compared: None,
            way: Way::Both,
            left_out: HashSet::new(),
            cursor: 0,
            scroll: UniformListScrollHandle::new(),
        });
        self.look_through(cx);
    }

    /// Looks through the two folders of the comparison again.
    pub fn look_through(&mut self, cx: &mut Context<Self>) {
        let Some(comparison) = &mut self.compare else {
            return;
        };
        comparison.progress.stop.store(true, Ordering::Relaxed);
        comparison.progress = Arc::default();
        comparison.compared = None;
        comparison.left_out.clear();
        comparison.cursor = 0;
        let progress = comparison.progress.clone();
        let (left, right) = (comparison.left.clone(), comparison.right.clone());
        cx.spawn(async move |this, cx| {
            let looking = progress.clone();
            let compared = cx
                .background_spawn(async move { compare(&left, &right, &looking) })
                .await;
            this.update(cx, |this, cx| {
                if let Some(comparison) = &mut this.compare
                    && Arc::ptr_eq(&comparison.progress, &progress)
                {
                    comparison.compared = Some(compared);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        // The count of what was looked at is drawn while it grows.
        let progress = comparison.progress.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let running = this.update(cx, |this, cx| {
                    let running = this.compare.as_ref().is_some_and(|comparison| {
                        comparison.compared.is_none()
                            && Arc::ptr_eq(&comparison.progress, &progress)
                    });
                    if running {
                        cx.notify();
                    }
                    running
                });
                if !running.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn set_compare_way(&mut self, way: Way) {
        if let Some(comparison) = &mut self.compare {
            comparison.way = way;
        }
    }

    /// Takes a row out of the copy, or puts it back.
    pub fn leave_out_of_compare(&mut self, index: usize) {
        let Some(comparison) = &mut self.compare else {
            return;
        };
        let Some(item) = comparison.items().get(index) else {
            return;
        };
        if act(item.verdict, comparison.way) != Act::Nothing && !comparison.left_out.remove(&index)
        {
            comparison.left_out.insert(index);
        }
    }

    /// Queues the copies the comparison shows, and closes it. What a copy
    /// takes the place of goes to the Recycle Bin.
    pub fn copy_compared(&mut self, cx: &mut Context<Self>) {
        let Some(comparison) = self.compare.take() else {
            return;
        };
        let mut queued = 0;
        for to_right in [true, false] {
            let plan = comparison.plan(to_right);
            if plan.is_empty() {
                continue;
            }
            queued += plan.len();
            let folder = if to_right {
                comparison.right.clone()
            } else {
                comparison.left.clone()
            };
            let (sources, into) = plan.into_iter().unzip();
            self.queue_job_each(
                ops::Kind::Copy,
                sources,
                into,
                folder,
                ops::Clash::Replace,
                cx,
            );
        }
        if queued == 0 {
            self.notice = Some(t("There was nothing to copy.").into());
            self.compare = Some(comparison);
        }
    }

    /// Puts what only the side that is copied to has on the deletion list.
    pub fn mark_compare_extras(&mut self, cx: &mut Context<Self>) {
        let Some(comparison) = &self.compare else {
            return;
        };
        let side = match comparison.way {
            Way::Both => return,
            Way::ToRight => &comparison.right,
            Way::ToLeft => &comparison.left,
        };
        let entries: Vec<Entry> = comparison
            .extras()
            .into_iter()
            .filter_map(|index| {
                let item = &comparison.items()[index];
                let seen = item.left.or(item.right)?;
                let path = side.join(&item.below);
                let name = path.file_name()?.to_string_lossy().into_owned();
                Some(Entry {
                    category: if seen.is_dir {
                        Category::Other
                    } else {
                        Category::from_name(&name)
                    },
                    name: name.into(),
                    is_dir: seen.is_dir,
                    size: if seen.is_dir { 0 } else { seen.size },
                    modified: seen.modified,
                    hidden: false,
                    cloud: false,
                    path,
                })
            })
            .filter(|entry| !self.is_marked(&entry.path))
            .collect();
        let count = entries.len() as u64;
        self.toggle_marks(entries, cx);
        self.notice = Some(if count == 0 {
            t("They are on the deletion list already.").into()
        } else {
            tn!(
                count,
                "{} item on the deletion list. Nothing is deleted until you review it there.",
                "{} items on the deletion list. Nothing is deleted until you review it there."
            )
            .into()
        });
    }

    pub fn compare_key(&mut self, key: &str, shift: bool, cx: &mut Context<Self>) {
        let Some(comparison) = &mut self.compare else {
            return;
        };
        let cursor = comparison.cursor;
        let last = comparison.items().len().saturating_sub(1);
        match key {
            "escape" => self.compare = None,
            "down" | "j" => comparison.move_cursor(cursor + 1),
            "up" | "k" => comparison.move_cursor(cursor.saturating_sub(1)),
            "pagedown" => comparison.move_cursor(cursor + 10),
            "pageup" => comparison.move_cursor(cursor.saturating_sub(10)),
            "home" | "g" if !shift => comparison.move_cursor(0),
            "end" | "g" => comparison.move_cursor(last),
            "tab" => {
                let at = Way::ALL.iter().position(|way| *way == comparison.way);
                let step = if shift { Way::ALL.len() - 1 } else { 1 };
                comparison.way = Way::ALL[(at.unwrap_or(0) + step) % Way::ALL.len()];
            }
            "space" => {
                self.leave_out_of_compare(cursor);
                if let Some(comparison) = &mut self.compare {
                    comparison.move_cursor(cursor + 1);
                }
            }
            "m" => self.mark_compare_extras(cx),
            "f5" => self.look_through(cx),
            "enter" if comparison.compared.is_some() => self.copy_compared(cx),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("estiba-compare-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        for side in ["left", "right"] {
            fs::create_dir_all(folder.join(side).join("shared/deep")).unwrap();
        }
        folder
    }

    fn write(path: PathBuf, text: &str, age: u64) {
        fs::write(&path, text).unwrap();
        let when = SystemTime::now() - Duration::from_secs(age);
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(when)
            .unwrap();
    }

    #[test]
    fn two_folders_are_told_apart_file_by_file() {
        let folder = scratch("apart");
        let (left, right) = (folder.join("left"), folder.join("right"));
        write(left.join("same.txt"), "tea", 500);
        write(right.join("Same.txt"), "tea", 501);
        write(left.join("shared/deep/newer.txt"), "new cargo", 100);
        write(right.join("shared/deep/newer.txt"), "old", 9000);
        write(left.join("shared/older.txt"), "old", 9000);
        write(right.join("shared/older.txt"), "new cargo", 100);
        write(left.join("other-size.txt"), "one", 300);
        write(right.join("other-size.txt"), "three", 300);
        fs::create_dir_all(left.join("only-here/inside")).unwrap();
        write(left.join("only-here/inside/crate.txt"), "12345", 10);
        write(left.join("only-here/top.txt"), "123", 10);
        write(right.join("only-there.txt"), "x", 10);
        write(left.join("thing"), "a file", 10);
        fs::create_dir(right.join("thing")).unwrap();

        let compared = compare(&left, &right, &Progress::default());
        let told: Vec<(String, Verdict)> = compared
            .items
            .iter()
            .map(|item| {
                (
                    item.below.to_string_lossy().replace('\\', "/"),
                    item.verdict,
                )
            })
            .collect();
        assert_eq!(
            told,
            [
                ("only-here".to_string(), Verdict::OnlyLeft),
                ("only-there.txt".to_string(), Verdict::OnlyRight),
                ("other-size.txt".to_string(), Verdict::Differs),
                ("shared/deep/newer.txt".to_string(), Verdict::LeftNewer),
                ("shared/older.txt".to_string(), Verdict::RightNewer),
                ("thing".to_string(), Verdict::Clash),
            ]
        );
        assert_eq!(compared.same, 1);
        assert_eq!(compared.items[0].left.map(|seen| seen.size), Some(8));

        let mut comparison = Comparison {
            left: left.clone(),
            right: right.clone(),
            progress: Arc::default(),
            compared: Some(compared),
            way: Way::Both,
            left_out: HashSet::new(),
            cursor: 0,
            scroll: UniformListScrollHandle::new(),
        };
        assert_eq!(
            comparison.plan(true),
            [
                (left.join("only-here"), right.clone()),
                (
                    left.join("shared/deep/newer.txt"),
                    right.join("shared/deep")
                ),
            ]
        );
        assert_eq!(comparison.tally(true), (2, 8 + 9, 0));
        assert_eq!(
            comparison.plan(false),
            [
                (right.join("only-there.txt"), left.clone()),
                (right.join("shared/older.txt"), left.join("shared")),
            ]
        );
        assert!(comparison.extras().is_empty());

        // One way, everything that differs goes, and what only the other
        // side has is left for the user to decide.
        comparison.way = Way::ToRight;
        comparison.left_out.insert(0);
        assert_eq!(comparison.plan(true).len(), 3);
        assert_eq!(comparison.tally(true).2, 1);
        assert!(comparison.plan(false).is_empty());
        assert_eq!(comparison.extras(), [1]);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_folder_is_not_compared_with_itself_or_with_one_inside_it() {
        let hold = Path::new(r"C:\hold");
        assert!(problem(hold, hold).is_some());
        assert!(problem(hold, &hold.join("crates")).is_some());
        assert!(problem(&hold.join("tea"), &hold.join("crates")).is_none());
    }
}
