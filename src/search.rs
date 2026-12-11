//! Looking through a folder and everything below it: for names, for a line
//! of text inside the files, or for every file there is. It runs on every
//! core and hands over what it finds as it goes. None of this knows about
//! GPUI.

use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read},
    ops::Range,
    os::windows::fs::MetadataExt as _,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::SystemTime,
};

use rayon::prelude::*;

use crate::listing::NOT_ON_THIS_DISK;

const HIDDEN: u32 = 0x2;
const SYSTEM: u32 = 0x4;
const DIRECTORY: u32 = 0x10;

/// No more than this is handed over. A list that long is not read by
/// anyone, and a narrower search finds the rest.
pub const MOST: usize = 100_000;
/// A line is read this far. What lies beyond counts as the next one.
const LINE_MOST: u64 = 64 * 1024;
/// A file with a zero byte this early is not text.
const BINARY_CHECK: usize = 8 * 1024;
/// A UTF-16 file is read whole, so only up to this size.
const WIDE_MOST: u64 = 16 * 1024 * 1024;
/// How much of a matching line is kept: this many characters, starting a
/// little before the match when the line is long.
const SHOWN: usize = 200;
const LEAD: usize = 40;

/// What to look for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum What {
    /// Every file below the folder, and no folders.
    Everything,
    /// Files and folders whose name has every word of the text, in any
    /// case. A word with `*` or `?` is a pattern for the whole name.
    Names(String),
    /// Files with a line that has the text, in any case.
    Contents(String),
}

impl What {
    /// Whether there is anything to look for.
    pub fn is_empty(&self) -> bool {
        match self {
            What::Everything => false,
            What::Names(text) | What::Contents(text) => text.trim().is_empty(),
        }
    }
}

/// The line of a file that has the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// From one.
    pub number: u32,
    /// The line without the space around it, cut when it is long.
    pub text: String,
    /// Where the text that was looked for is in `text`.
    pub found: Range<usize>,
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub hidden: bool,
    /// Kept somewhere else and fetched when it is read.
    pub cloud: bool,
    /// The first line with the text, when the contents were looked through.
    pub line: Option<Line>,
}

/// Shared with the UI while the search runs.
#[derive(Default)]
pub struct Progress {
    /// Files and folders looked at: by name, or read for a search in
    /// contents.
    pub looked: AtomicU64,
    pub stop: AtomicBool,
    /// Files kept in the cloud, which a search in contents does not read.
    pub in_cloud: AtomicU64,
    /// It found `MOST` and looked no further.
    pub full: AtomicBool,
    count: AtomicU64,
    found: Mutex<Vec<Hit>>,
}

impl Progress {
    /// What was found since the last call.
    pub fn take_found(&self) -> Vec<Hit> {
        std::mem::take(
            &mut *self
                .found
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn add(&self, hit: Hit) {
        if self.count.fetch_add(1, Ordering::Relaxed) >= MOST as u64 {
            self.full.store(true, Ordering::Relaxed);
            self.stop.store(true, Ordering::Relaxed);
            return;
        }
        self.found
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(hit);
    }
}

enum Word {
    Part(String),
    Pattern(Vec<char>),
}

/// The words a name has to have.
struct Names(Vec<Word>);

impl Names {
    fn new(text: &str) -> Names {
        Names(
            text.split_whitespace()
                .map(|word| {
                    let word = word.to_lowercase();
                    if word.contains(['*', '?']) {
                        Word::Pattern(word.chars().collect())
                    } else {
                        Word::Part(word)
                    }
                })
                .collect(),
        )
    }

    fn fit(&self, name: &str) -> bool {
        let lower = name.to_lowercase();
        let mut letters: Option<Vec<char>> = None;
        self.0.iter().all(|word| match word {
            Word::Part(part) => lower.contains(part.as_str()),
            Word::Pattern(pattern) => {
                let letters = letters.get_or_insert_with(|| lower.chars().collect());
                fits_pattern(pattern, letters)
            }
        })
    }
}

/// Whether a whole name fits a pattern, where `*` stands for any run of
/// characters and `?` for one.
fn fits_pattern(pattern: &[char], name: &[char]) -> bool {
    let (mut at, mut seen) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while seen < name.len() {
        if at < pattern.len() && (pattern[at] == '?' || pattern[at] == name[seen]) {
            at += 1;
            seen += 1;
        } else if at < pattern.len() && pattern[at] == '*' {
            star = Some((at, seen));
            at += 1;
        } else if let Some((star_at, taken)) = star {
            at = star_at + 1;
            seen = taken + 1;
            star = Some((star_at, taken + 1));
        } else {
            return false;
        }
    }
    pattern[at..].iter().all(|&letter| letter == '*')
}

/// The text to find in a line, in lower case.
struct Needle {
    lower: String,
    /// Plain ASCII is looked for in the bytes as they are, which is most
    /// searches and many times faster.
    ascii: bool,
}

impl Needle {
    fn new(text: &str) -> Needle {
        let lower = text.trim().to_lowercase();
        Needle {
            ascii: lower.is_ascii(),
            lower,
        }
    }

    /// Where the text is in a line of bytes, as the three parts of the
    /// line: before it, the text itself, and after it.
    fn split(&self, line: &[u8]) -> Option<(String, String, String)> {
        if self.ascii {
            let needle = self.lower.as_bytes();
            let (first, upper) = (needle[0], needle[0].to_ascii_uppercase());
            let last = line.len().checked_sub(needle.len())?;
            let at = (0..=last).find(|&at| {
                (line[at] == first || line[at] == upper)
                    && line[at..at + needle.len()].eq_ignore_ascii_case(needle)
            })?;
            let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
            let end = at + needle.len();
            return Some((text(&line[..at]), text(&line[at..end]), text(&line[end..])));
        }
        self.split_text(&String::from_utf8_lossy(line))
    }

    fn split_text(&self, line: &str) -> Option<(String, String, String)> {
        let lower = line.to_lowercase();
        let at = lower.find(&self.lower)?;
        // Lower case has the same number of characters in all but a few
        // letters, so the place in one is the place in the other.
        let before = lower[..at].chars().count();
        let length = self.lower.chars().count();
        let mut letters = line.chars();
        let head: String = letters.by_ref().take(before).collect();
        let hit: String = letters.by_ref().take(length).collect();
        Some((head, hit, letters.collect()))
    }
}

/// The part of a matching line worth showing: without the space around it,
/// with tabs as spaces, and starting near the match when it is far in.
fn excerpt(number: u32, before: &str, hit: &str, after: &str) -> Line {
    let clean = |text: &str| -> String {
        text.chars()
            .map(|letter| if letter == '\t' { ' ' } else { letter })
            .filter(|letter| !letter.is_control())
            .collect()
    };
    let before = clean(before.trim_start());
    let count = before.chars().count();
    let mut text = if count > LEAD + LEAD / 2 {
        let kept: String = before.chars().skip(count - LEAD).collect();
        format!("\u{2026}{}", kept.trim_start())
    } else {
        before
    };
    let start = text.len();
    text.push_str(&clean(hit));
    let end = text.len();
    let room = SHOWN.saturating_sub(text.chars().count());
    text.extend(clean(after.trim_end()).chars().take(room));
    Line {
        number,
        text,
        found: start..end,
    }
}

/// The first line of a file that has the text. A file that is not text has
/// none.
fn first_line(path: &Path, needle: &Needle, progress: &Progress) -> Option<Line> {
    let file = File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    let mut reader = BufReader::with_capacity(128 * 1024, file);
    let head = reader.fill_buf().ok()?;
    let big_endian = head.starts_with(&[0xFE, 0xFF]);
    if big_endian || head.starts_with(&[0xFF, 0xFE]) {
        if length > WIDE_MOST {
            return None;
        }
        let mut bytes = Vec::with_capacity(length as usize);
        reader.read_to_end(&mut bytes).ok()?;
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| {
                if big_endian {
                    u16::from_be_bytes(pair)
                } else {
                    u16::from_le_bytes(pair)
                }
            })
            .collect();
        let text = String::from_utf16_lossy(&units);
        return text.lines().zip(1..).find_map(|(line, number)| {
            let (before, hit, after) = needle.split_text(line)?;
            Some(excerpt(number, &before, &hit, &after))
        });
    }
    if head[..head.len().min(BINARY_CHECK)].contains(&0) {
        return None;
    }
    let mut line = Vec::new();
    let mut number = 0u32;
    let mut whole = true;
    loop {
        line.clear();
        let read = (&mut reader)
            .take(LINE_MOST)
            .read_until(b'\n', &mut line)
            .ok()?;
        if read == 0 || (number.is_multiple_of(512) && progress.stopped()) {
            return None;
        }
        if whole {
            number += 1;
        }
        whole = line.ends_with(b"\n");
        if let Some((before, hit, after)) = needle.split(&line) {
            return Some(excerpt(number, &before, &hit, &after));
        }
    }
}

struct Job<'a> {
    what: &'a What,
    names: Names,
    needle: Needle,
    with_hidden: bool,
    progress: &'a Progress,
}

/// A file whose contents are still to be read.
struct Unread {
    path: PathBuf,
    name: String,
    size: u64,
    modified: Option<SystemTime>,
    hidden: bool,
}

fn walk(folder: &Path, job: &Job) {
    let progress = job.progress;
    let Ok(listed) = fs::read_dir(folder) else {
        return;
    };
    let mut folders = Vec::new();
    let mut unread = Vec::new();
    for item in listed.flatten() {
        if progress.stopped() {
            return;
        }
        let Ok(meta) = item.metadata() else { continue };
        let attributes = meta.file_attributes();
        let hidden = attributes & (HIDDEN | SYSTEM) != 0;
        if hidden && !job.with_hidden {
            continue;
        }
        let path = item.path();
        // A link to a folder is neither a folder to go into nor a file:
        // what it leads to is found where it really is.
        if meta.is_dir() {
            folders.push(path.clone());
        }
        let is_dir = attributes & DIRECTORY != 0;
        let hit = |line| Hit {
            name: item.file_name().to_string_lossy().into_owned(),
            path: path.clone(),
            is_dir,
            size: if is_dir { 0 } else { meta.len() },
            modified: meta.modified().ok(),
            hidden,
            cloud: attributes & NOT_ON_THIS_DISK != 0,
            line,
        };
        match job.what {
            What::Everything => {
                if !is_dir {
                    progress.looked.fetch_add(1, Ordering::Relaxed);
                    progress.add(hit(None));
                }
            }
            What::Names(_) => {
                progress.looked.fetch_add(1, Ordering::Relaxed);
                if job.names.fit(&item.file_name().to_string_lossy()) {
                    progress.add(hit(None));
                }
            }
            What::Contents(_) if !meta.is_file() || meta.len() == 0 => {}
            What::Contents(_) if attributes & NOT_ON_THIS_DISK != 0 => {
                progress.in_cloud.fetch_add(1, Ordering::Relaxed);
            }
            What::Contents(_) => {
                let hit = hit(None);
                unread.push(Unread {
                    path: hit.path,
                    name: hit.name,
                    size: hit.size,
                    modified: hit.modified,
                    hidden,
                });
            }
        }
    }
    unread.into_par_iter().for_each(|file| {
        if progress.stopped() {
            return;
        }
        progress.looked.fetch_add(1, Ordering::Relaxed);
        if let Some(line) = first_line(&file.path, &job.needle, progress) {
            progress.add(Hit {
                path: file.path,
                name: file.name,
                is_dir: false,
                size: file.size,
                modified: file.modified,
                hidden: file.hidden,
                cloud: false,
                line: Some(line),
            });
        }
    });
    folders
        .into_par_iter()
        .for_each(|folder| walk(&folder, job));
}

/// Looks through `root` and all that is below it, on every core, until it
/// is done, `progress.stop` is set, or it has found `MOST`. What it finds
/// goes into `progress` as it is found. Hidden files and folders are left
/// out, with all that is in them, unless `with_hidden` is set. A link to a
/// folder is never followed, and a file kept in the cloud is never read.
pub fn run(root: &Path, what: &What, with_hidden: bool, progress: &Progress) {
    if what.is_empty() {
        return;
    }
    let text = match what {
        What::Everything => "",
        What::Names(text) | What::Contents(text) => text.as_str(),
    };
    let job = Job {
        what,
        names: Names::new(text),
        needle: Needle::new(text),
        with_hidden,
        progress,
    };
    walk(root, &job);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("estiba-search-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join("src/deep")).unwrap();
        fs::create_dir_all(folder.join("Notes")).unwrap();
        fs::write(folder.join("readme.md"), "Estiba\n\nA file explorer.\n").unwrap();
        fs::write(
            folder.join("src/main.rs"),
            "fn main() {\n    let hold = Stowage::new();\n}\n",
        )
        .unwrap();
        fs::write(
            folder.join("src/deep/notes.txt"),
            "first\n\tthe STOWAGE plan\n",
        )
        .unwrap();
        fs::write(folder.join("Notes/picture.bin"), b"stowage\0\x01\x02").unwrap();
        folder
    }

    fn found(root: &Path, what: What) -> Vec<Hit> {
        let progress = Progress::default();
        run(root, &what, false, &progress);
        let mut hits = progress.take_found();
        hits.sort_by(|a, b| a.path.cmp(&b.path));
        hits
    }

    fn names(hits: &[Hit]) -> Vec<&str> {
        hits.iter().map(|hit| hit.name.as_str()).collect()
    }

    #[test]
    fn a_name_has_every_word_in_any_case() {
        let names = Names::new("Port  2024");
        assert!(names.fit("Report 2024.pdf"));
        assert!(names.fit("2024-PORTO.jpg"));
        assert!(!names.fit("Report 2023.pdf"));
        assert!(Names::new("").fit("anything"));
    }

    #[test]
    fn a_pattern_stands_for_the_whole_name() {
        let fits = |pattern: &str, name: &str| Names::new(pattern).fit(name);
        assert!(fits("*.rs", "main.RS"));
        assert!(!fits("*.rs", "main.rs.bak"));
        assert!(fits("ma?n.*", "main.rs"));
        assert!(fits("*", ""));
        assert!(fits("a*b*c", "aXXbYYc"));
        assert!(!fits("a*b*c", "aXXbYY"));
        assert!(fits("*.rs main", "main.rs"));
        assert!(!fits("?", "ab"));
    }

    #[test]
    fn names_are_found_in_every_folder_below() {
        let root = scratch("names");
        let hits = found(&root, What::Names("notes".into()));
        assert_eq!(names(&hits), ["Notes", "notes.txt"]);
        assert!(hits[0].is_dir && !hits[1].is_dir);
        let hits = found(&root, What::Names("*.rs".into()));
        assert_eq!(names(&hits), ["main.rs"]);
        assert_eq!(hits[0].size, 45);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_line_with_the_text_comes_with_its_number() {
        let root = scratch("contents");
        let hits = found(&root, What::Contents("stowage".into()));
        assert_eq!(names(&hits), ["notes.txt", "main.rs"]);
        let line = hits[0].line.as_ref().unwrap();
        assert_eq!((line.number, line.text.as_str()), (2, "the STOWAGE plan"));
        assert_eq!(&line.text[line.found.clone()], "STOWAGE");
        let line = hits[1].line.as_ref().unwrap();
        assert_eq!(line.number, 2);
        assert_eq!(&line.text[line.found.clone()], "Stowage");
        assert!(found(&root, What::Contents("nowhere".into())).is_empty());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn text_in_other_alphabets_and_in_utf_16_is_found() {
        let root = scratch("wide");
        fs::write(root.join("carta.txt"), "uno\nla CAMIÓN azul\n").unwrap();
        let mut wide = vec![0xFF, 0xFE];
        for unit in "primera\r\nel camión rojo\r\n".encode_utf16() {
            wide.extend(unit.to_le_bytes());
        }
        fs::write(root.join("wide.txt"), wide).unwrap();
        let hits = found(&root, What::Contents("camión".into()));
        assert_eq!(names(&hits), ["carta.txt", "wide.txt"]);
        let line = hits[0].line.as_ref().unwrap();
        assert_eq!(&line.text[line.found.clone()], "CAMIÓN");
        let line = hits[1].line.as_ref().unwrap();
        assert_eq!((line.number, line.text.as_str()), (2, "el camión rojo"));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_long_line_shows_the_part_with_the_text() {
        let far = format!("{}needle and the rest", "x".repeat(500));
        let needle = Needle::new("needle");
        let (before, hit, after) = needle.split(far.as_bytes()).unwrap();
        let line = excerpt(7, &before, &hit, &after);
        assert!(line.text.starts_with('\u{2026}'));
        assert_eq!(&line.text[line.found.clone()], "needle");
        assert!(line.text.chars().count() <= SHOWN);
        assert!(line.text.ends_with("and the rest"));
    }

    #[test]
    fn everything_is_every_file_and_no_folder() {
        let root = scratch("everything");
        let hits = found(&root, What::Everything);
        assert_eq!(
            names(&hits),
            ["picture.bin", "readme.md", "notes.txt", "main.rs"]
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn nothing_is_looked_for_without_a_text_or_after_a_stop() {
        let root = scratch("stop");
        assert!(found(&root, What::Names("  ".into())).is_empty());
        let progress = Progress::default();
        progress.stop.store(true, Ordering::Relaxed);
        run(&root, &What::Everything, false, &progress);
        assert!(progress.take_found().is_empty());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn it_stops_at_the_most_it_hands_over() {
        let progress = Progress::default();
        progress.count.store(MOST as u64, Ordering::Relaxed);
        progress.add(Hit {
            path: PathBuf::from("one"),
            name: "one".into(),
            is_dir: false,
            size: 0,
            modified: None,
            hidden: false,
            cloud: false,
            line: None,
        });
        assert!(progress.take_found().is_empty());
        assert!(progress.full.load(Ordering::Relaxed) && progress.stopped());
    }
}
