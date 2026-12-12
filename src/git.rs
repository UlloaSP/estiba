//! What git says about the files of a repository: which have changed, which
//! it does not track, and the branch that is checked out.
//!
//! Git itself is asked, in the background. A repository can name programs
//! for git to run on its files, and a folder somebody sent may be one, so
//! git is told to run none of them, and a repository that asks for one is
//! left alone.

use std::{
    collections::{HashMap, HashSet},
    fs, io,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use gpui::{AppContext, Context};

use crate::{
    app::{Estiba, Mode},
    files,
    lang::t,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// The least time between two questions about one repository. One that is
/// slow to answer waits four times what it took.
const REST: Duration = Duration::from_secs(1);
/// An answer older than this is asked for again when a folder of the
/// repository opens.
const FRESH: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    /// A folder with changes somewhere below it.
    Inside,
    Modified,
    /// Changed, and all of the change is in the next commit.
    Staged,
    Added,
    Untracked,
    Conflict,
    Ignored,
}

impl State {
    pub fn letter(self) -> &'static str {
        match self {
            State::Inside => "\u{2022}",
            State::Modified | State::Staged => "M",
            State::Added => "A",
            State::Untracked => "?",
            State::Conflict => "!",
            State::Ignored => "I",
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            State::Inside => t("Changes inside"),
            State::Modified => t("Modified"),
            State::Staged => t("Modified, staged"),
            State::Added => t("Added"),
            State::Untracked => t("Not tracked"),
            State::Conflict => t("In conflict"),
            State::Ignored => t("Ignored"),
        }
    }
}

#[derive(Default, Debug)]
pub struct Repo {
    /// The branch, or the start of the commit when no branch is checked out.
    pub branch: String,
    pub ahead: u32,
    pub behind: u32,
    states: HashMap<PathBuf, State>,
    /// A whole folder is untracked or ignored, and so is what it holds.
    whole: bool,
}

impl Repo {
    pub fn state_of(&self, path: &Path) -> Option<State> {
        if self.states.is_empty() {
            return None;
        }
        if let Some(state) = self.states.get(path) {
            return Some(*state);
        }
        if !self.whole {
            return None;
        }
        path.ancestors()
            .skip(1)
            .find_map(|folder| self.states.get(folder))
            .copied()
            .filter(|state| matches!(state, State::Untracked | State::Ignored))
    }

    /// The branch with how far it is from the one it follows.
    pub fn branch_line(&self) -> String {
        let mut line = self.branch.clone();
        if self.ahead > 0 {
            line.push_str(&format!(" \u{2191}{}", self.ahead));
        }
        if self.behind > 0 {
            line.push_str(&format!(" \u{2193}{}", self.behind));
        }
        line
    }
}

/// The repository a folder is in: the nearest folder above it, or itself,
/// that holds a `.git`.
pub fn root_of(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .find(|folder| folder.join(".git").symlink_metadata().is_ok())
        .map(Path::to_path_buf)
}

/// Whether a repository's own settings name a program for git to run on
/// its files, or more settings to read from somewhere else. A section can
/// start anywhere in a line.
fn asks_for_a_program(config: &str) -> bool {
    let config = config.to_ascii_lowercase();
    config.contains("[filter") || config.contains("[include")
}

/// The settings a repository brings with it, wherever its `.git` keeps
/// them. `None` when the `.git` cannot be made sense of.
fn own_settings(root: &Path) -> Option<Vec<PathBuf>> {
    let dot = root.join(".git");
    let dir = if dot.is_dir() {
        dot
    } else {
        let text = fs::read_to_string(&dot).ok()?;
        root.join(text.trim().strip_prefix("gitdir:")?.trim())
    };
    let common = match fs::read_to_string(dir.join("commondir")) {
        Ok(shared) => dir.join(shared.trim()),
        Err(_) => dir.clone(),
    };
    Some(vec![
        dir.join("config"),
        dir.join("config.worktree"),
        common.join("config"),
        common.join("config.worktree"),
    ])
}

fn is_safe_to_ask(root: &Path) -> bool {
    let Some(settings) = own_settings(root) else {
        return false;
    };
    settings.iter().all(|file| match fs::read(file) {
        Ok(text) => !asks_for_a_program(&String::from_utf8_lossy(&text)),
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    })
}

/// Asks git about a repository. An error means git could not be started;
/// `None` that it had no answer, or that the repository was not asked.
pub fn read(root: &Path) -> io::Result<Option<Repo>> {
    if !is_safe_to_ask(root) {
        return Ok(None);
    }
    // A watcher program, a lock on the index, a fetch of what a partial
    // clone left out and a look into submodules are all ways for git to
    // start something or write something. Each is turned off here.
    let answer = Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--no-renames",
            "--ignore-submodules=all",
            "--untracked-files=normal",
            "--ignored=matching",
        ])
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "none")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    Ok(answer.status.success().then(|| parse(root, &answer.stdout)))
}

/// Reads what `git status --porcelain=v2 -z --branch` wrote.
pub fn parse(root: &Path, answer: &[u8]) -> Repo {
    let mut repo = Repo::default();
    let mut commit = String::new();
    let mut records = answer.split(|byte| *byte == 0);
    while let Some(record) = records.next() {
        let record = String::from_utf8_lossy(record);
        let Some((kind, rest)) = record.split_once(' ') else {
            continue;
        };
        // How many fields stand before the path.
        let fields = match kind {
            "#" => {
                let (name, value) = rest.split_once(' ').unwrap_or((rest, ""));
                match name {
                    "branch.oid" => commit = value.to_string(),
                    "branch.head" => repo.branch = value.to_string(),
                    "branch.ab" => {
                        let count = |sign: char| {
                            value
                                .split(' ')
                                .find_map(|part| part.strip_prefix(sign)?.parse().ok())
                                .unwrap_or(0)
                        };
                        repo.ahead = count('+');
                        repo.behind = count('-');
                    }
                    _ => {}
                }
                continue;
            }
            "1" => 7,
            "2" => {
                // The name it had before comes as a record of its own.
                records.next();
                8
            }
            "u" => 9,
            "?" | "!" => 0,
            _ => continue,
        };
        let Some(path) = rest.splitn(fields + 1, ' ').nth(fields) else {
            continue;
        };
        let mut codes = rest.chars();
        let (index, tree) = (codes.next(), codes.next());
        let state = match kind {
            "?" => Some(State::Untracked),
            "!" => Some(State::Ignored),
            "u" => Some(State::Conflict),
            // Deleted: there is no file to say it of, only its folders.
            _ if index == Some('D') || tree == Some('D') => None,
            _ if index == Some('A') => Some(State::Added),
            _ if tree == Some('.') => Some(State::Staged),
            _ => Some(State::Modified),
        };
        let mut full = root.to_path_buf();
        full.extend(path.trim_end_matches('/').split('/'));
        if path.ends_with('/') {
            repo.whole = true;
        }
        if state != Some(State::Ignored) {
            for folder in full.ancestors().skip(1) {
                if !folder.starts_with(root)
                    || repo.states.insert(folder.to_path_buf(), State::Inside)
                        == Some(State::Inside)
                {
                    break;
                }
            }
        }
        if let Some(state) = state {
            repo.states.insert(full, state);
        }
    }
    if repo.branch == "(detached)" {
        repo.branch = commit.chars().take(7).collect();
    }
    repo
}

struct Held {
    repo: Option<Repo>,
    asked: Option<Instant>,
    /// Not asked again before this.
    rests_until: Instant,
    reading: bool,
    stale: bool,
    waking: bool,
}

#[derive(Default)]
pub struct Git {
    /// Git could not be started, and is not tried again.
    absent: bool,
    /// The repository each folder on show is in. A guess from the
    /// repositories already known, until the disk has been looked at.
    homes: HashMap<PathBuf, Option<PathBuf>>,
    finding: HashSet<PathBuf>,
    repos: HashMap<PathBuf, Held>,
}

impl Git {
    fn held_of(&self, path: &Path) -> Option<(&PathBuf, &Held)> {
        self.repos
            .iter()
            .filter(|(root, _)| path.starts_with(root))
            .max_by_key(|(root, _)| root.as_os_str().len())
    }

    /// The repository a path is in, of the ones that have been read.
    pub fn repo_of(&self, path: &Path) -> Option<&Repo> {
        self.held_of(path)?.1.repo.as_ref()
    }

    pub fn state_of(&self, path: &Path) -> Option<State> {
        self.repo_of(path)?.state_of(path)
    }

    /// Something changed in this folder or below it. What git ignores
    /// changes all the time and changes nothing git says.
    pub fn touched(&mut self, folder: &Path) {
        if self.state_of(folder) == Some(State::Ignored) {
            return;
        }
        // A `.git` may have appeared where there was none.
        self.homes
            .retain(|dir, home| home.is_some() || !dir.starts_with(folder));
        for (root, held) in &mut self.repos {
            if folder.starts_with(root) {
                held.stale = true;
            }
        }
    }

    pub fn touched_everywhere(&mut self) {
        self.homes.clear();
        for held in self.repos.values_mut() {
            held.stale = true;
        }
    }
}

impl Estiba {
    /// Run before every frame: finds the repository of each folder on show
    /// and asks git about the ones whose answer is missing or out of date,
    /// one question to a repository at a time.
    pub fn sync_git(&mut self, cx: &mut Context<Self>) {
        if self.git.absent || self.mode != Mode::Browse {
            return;
        }
        let tab = &self.tabs[self.active];
        let shown: Vec<PathBuf> = std::iter::once(tab)
            .chain(tab.other.as_deref())
            .map(|pane| pane.dir.clone())
            .filter(|dir| !files::is_far(dir) && crate::special::name(dir).is_none())
            .collect();
        let open: Vec<&Path> = self
            .tabs
            .iter()
            .flat_map(|tab| std::iter::once(tab).chain(tab.other.as_deref()))
            .map(|pane| pane.dir.as_path())
            .collect();
        let git = &mut self.git;
        git.homes.retain(|dir, _| shown.contains(dir));
        git.repos
            .retain(|root, held| held.reading || open.iter().any(|dir| dir.starts_with(root)));

        let now = Instant::now();
        for dir in &shown {
            if git.homes.contains_key(dir) {
                continue;
            }
            let guess = git.held_of(dir).map(|(root, _)| root.clone());
            if let Some(held) = guess.as_ref().and_then(|root| git.repos.get_mut(root))
                && held.asked.is_none_or(|at| now.duration_since(at) > FRESH)
            {
                held.stale = true;
            }
            git.homes.insert(dir.clone(), guess);
            if !git.finding.insert(dir.clone()) {
                continue;
            }
            let dir = dir.clone();
            cx.spawn(async move |this, cx| {
                let target = dir.clone();
                let root = cx.background_spawn(async move { root_of(&target) }).await;
                this.update(cx, |this, cx| {
                    let git = &mut this.git;
                    git.finding.remove(&dir);
                    let Some(home) = git.homes.get_mut(&dir) else {
                        return;
                    };
                    *home = root.clone();
                    if let Some(root) = root {
                        git.repos.entry(root).or_insert(Held {
                            repo: None,
                            asked: None,
                            rests_until: Instant::now(),
                            reading: false,
                            stale: true,
                            waking: false,
                        });
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }

        for (root, held) in &mut git.repos {
            let wanted = held.stale && !held.reading;
            if !wanted || !shown.iter().any(|dir| dir.starts_with(root)) {
                continue;
            }
            let root = root.clone();
            if now < held.rests_until {
                if !std::mem::replace(&mut held.waking, true) {
                    let rest = held.rests_until - now;
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(rest).await;
                        this.update(cx, |this, cx| {
                            if let Some(held) = this.git.repos.get_mut(&root) {
                                held.waking = false;
                            }
                            cx.notify();
                        })
                        .ok();
                    })
                    .detach();
                }
                continue;
            }
            held.reading = true;
            held.stale = false;
            held.asked = Some(now);
            cx.spawn(async move |this, cx| {
                let target = root.clone();
                let started = Instant::now();
                let answer = cx.background_spawn(async move { read(&target) }).await;
                let took = started.elapsed();
                this.update(cx, |this, cx| {
                    let git = &mut this.git;
                    match answer {
                        Err(_) => {
                            git.absent = true;
                            git.repos.clear();
                            git.homes.clear();
                        }
                        Ok(repo) => {
                            if let Some(held) = git.repos.get_mut(&root) {
                                held.repo = repo;
                                held.reading = false;
                                held.rests_until = Instant::now() + REST.max(took * 4);
                            }
                        }
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_file_gets_what_git_says_of_it_and_its_folders_know_of_it() {
        let root = Path::new(r"C:\repo");
        let answer = [
            "# branch.oid 1234567890abcdef",
            "# branch.head main",
            "# branch.upstream origin/main",
            "# branch.ab +2 -1",
            "1 .M N... 100644 100644 100644 aaaa bbbb src/deep/lib.rs",
            "1 M. N... 100644 100644 100644 aaaa bbbb with space.txt",
            "1 A. N... 000000 100644 100644 0000 bbbb new.rs",
            "1 .D N... 100644 100644 000000 aaaa bbbb docs/gone.md",
            "2 R. N... 100644 100644 100644 aaaa bbbb R100 after.txt",
            "before.txt",
            "u UU N... 100644 100644 100644 100644 aaaa bbbb cccc both.txt",
            "? notes/",
            "! target/",
        ]
        .join("\0");
        let repo = parse(root, answer.as_bytes());
        let state = |path: &str| repo.state_of(&root.join(path));

        assert_eq!(repo.branch_line(), "main \u{2191}2 \u{2193}1");
        assert_eq!(state(r"src\deep\lib.rs"), Some(State::Modified));
        assert_eq!(state(r"src\deep"), Some(State::Inside));
        assert_eq!(state("src"), Some(State::Inside));
        assert_eq!(repo.state_of(root), Some(State::Inside));
        assert_eq!(state(r"src\main.rs"), None);
        assert_eq!(state("with space.txt"), Some(State::Staged));
        assert_eq!(state("new.rs"), Some(State::Added));
        assert_eq!(state(r"docs\gone.md"), None);
        assert_eq!(state("docs"), Some(State::Inside));
        assert_eq!(state("after.txt"), Some(State::Staged));
        assert_eq!(state("before.txt"), None);
        assert_eq!(state("both.txt"), Some(State::Conflict));
        assert_eq!(state("notes"), Some(State::Untracked));
        assert_eq!(state(r"notes\today\one.txt"), Some(State::Untracked));
        assert_eq!(state("target"), Some(State::Ignored));
        assert_eq!(state(r"target\debug\estiba.exe"), Some(State::Ignored));
        assert_eq!(repo.state_of(Path::new(r"C:\other\file.txt")), None);
    }

    #[test]
    fn a_commit_stands_in_for_a_branch_that_is_not_there() {
        let answer = "# branch.oid 1234567890abcdef\0# branch.head (detached)\0";
        let repo = parse(Path::new(r"C:\repo"), answer.as_bytes());
        assert_eq!(repo.branch_line(), "1234567");
    }

    /// A repository with one commit and a change since, made with the git
    /// on this machine. `None` where there is none.
    fn scratch(name: &str) -> Option<PathBuf> {
        let folder = std::env::temp_dir().join(format!("estiba-git-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("kept.txt"), "one\n").unwrap();
        let git = |arguments: &[&str]| {
            Command::new("git")
                .arg("-C")
                .arg(&folder)
                .args([
                    "-c",
                    "user.name=Estiba",
                    "-c",
                    "user.email=estiba@example.com",
                ])
                .args(arguments)
                .output()
                .is_ok_and(|done| done.status.success())
        };
        if !git(&["init", "--quiet", "--initial-branch=hold"]) {
            let _ = fs::remove_dir_all(&folder);
            return None;
        }
        assert!(git(&["add", "kept.txt"]));
        assert!(git(&["commit", "--quiet", "--message", "first"]));
        fs::write(folder.join("kept.txt"), "one\ntwo\n").unwrap();
        fs::write(folder.join("fresh.txt"), "new\n").unwrap();
        Some(folder)
    }

    #[test]
    fn git_is_asked_without_running_what_the_repository_names() {
        let Some(folder) = scratch("watcher") else {
            return;
        };
        // Git would run this through a shell on every status.
        fs::write(
            folder.join(".git").join("config"),
            "[core]\n\tfsmonitor = touch ran-it\n",
        )
        .unwrap();
        let repo = read(&folder).unwrap().unwrap();
        assert_eq!(repo.branch, "hold");
        assert_eq!(
            repo.state_of(&folder.join("kept.txt")),
            Some(State::Modified)
        );
        assert_eq!(
            repo.state_of(&folder.join("fresh.txt")),
            Some(State::Untracked)
        );
        assert_eq!(repo.state_of(&folder), Some(State::Inside));
        assert!(!folder.join("ran-it").exists());

        fs::write(
            folder.join(".git").join("config"),
            "[core][filter \"x\"]\n\tclean = touch ran-it\n",
        )
        .unwrap();
        fs::write(folder.join(".gitattributes"), "* filter=x\n").unwrap();
        assert!(read(&folder).unwrap().is_none());
        assert!(!folder.join("ran-it").exists());
        let _ = fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_repository_that_names_a_program_is_not_asked() {
        assert!(!asks_for_a_program(
            "[core]\n\tbare = false\n[remote \"origin\"]\n\turl = https://example.com/a.git\n"
        ));
        assert!(asks_for_a_program(
            "[core]\n[Filter \"x\"]\n\tclean = calc.exe\n"
        ));
        assert!(asks_for_a_program("[core][filter \"x\"] clean = calc.exe"));
        assert!(asks_for_a_program("[includeIf \"gitdir:/\"]\n\tpath = x"));
    }
}
