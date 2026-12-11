//! What a scan is narrowed to: by name, file type, size and age.
//!
//! A query is a line of text. Each part is one condition, and a file has to
//! meet them all:
//!
//! ```text
//! report            a name, or a folder above the file, containing "report"
//! .mp4  ext:mp4     that extension (several extensions: any of them)
//! noext             no extension
//! type:video        that file category (several: any of them)
//! >100mb  <2gb      size
//! older:2y          not modified in the last two years (d, w, m, y)
//! newer:30d         modified in the last thirty days
//! ```

use std::time::{Duration, SystemTime};

use crate::theme::Category;

const DAY: u64 = 24 * 60 * 60;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    /// Lower case. Each one has to be in the file's name or in the name of a
    /// folder above it.
    words: Vec<String>,
    extensions: Vec<Box<str>>,
    categories: Vec<Category>,
    min_size: Option<u64>,
    max_size: Option<u64>,
    older_than: Option<Duration>,
    newer_than: Option<Duration>,
}

fn parse_size(text: &str) -> Option<u64> {
    let text = text.to_ascii_lowercase();
    let digits = text
        .find(|ch: char| !ch.is_ascii_digit() && ch != '.')
        .unwrap_or(text.len());
    let value: f64 = text[..digits].parse().ok()?;
    let unit = match text[digits..].trim_end_matches('b') {
        "" => 1u64,
        "k" => 1 << 10,
        "m" => 1 << 20,
        "g" => 1 << 30,
        "t" => 1 << 40,
        _ => return None,
    };
    Some((value * unit as f64) as u64)
}

fn parse_age(text: &str) -> Option<Duration> {
    let text = text.to_ascii_lowercase();
    let digits = text
        .find(|ch: char| !ch.is_ascii_digit())
        .unwrap_or(text.len());
    let value: u64 = text[..digits].parse().ok()?;
    let days = match &text[digits..] {
        "d" | "" => 1,
        "w" => 7,
        "m" => 30,
        "y" => 365,
        _ => return None,
    };
    Some(Duration::from_secs(value * days * DAY))
}

fn parse_category(text: &str) -> Option<Category> {
    let text = text.to_ascii_lowercase();
    if text.is_empty() {
        return None;
    }
    Category::ALL.into_iter().find(|category| {
        category
            .short_label()
            .to_ascii_lowercase()
            .starts_with(&text)
    })
}

impl Query {
    pub fn parse(text: &str) -> Query {
        let mut query = Query::default();
        for token in text.split_whitespace() {
            let lower = token.to_lowercase();
            let sized = lower.strip_prefix("size:").unwrap_or(&lower);
            if lower == "noext" {
                query.extensions.push("".into());
            } else if let Some(ext) = lower.strip_prefix("ext:").filter(|ext| !ext.is_empty()) {
                query.extensions.push(ext.trim_start_matches('.').into());
            } else if let Some(ext) = lower
                .strip_prefix('.')
                .filter(|ext| !ext.is_empty() && ext.chars().all(char::is_alphanumeric))
            {
                query.extensions.push(ext.into());
            } else if let Some(category) = lower.strip_prefix("type:").and_then(parse_category) {
                query.categories.push(category);
            } else if let Some(size) = sized
                .strip_prefix(">=")
                .or_else(|| sized.strip_prefix('>'))
                .and_then(parse_size)
            {
                query.min_size = Some(size);
            } else if let Some(size) = sized
                .strip_prefix("<=")
                .or_else(|| sized.strip_prefix('<'))
                .and_then(parse_size)
            {
                query.max_size = Some(size);
            } else if let Some(age) = lower.strip_prefix("older:").and_then(parse_age) {
                query.older_than = Some(age);
            } else if let Some(age) = lower.strip_prefix("newer:").and_then(parse_age) {
                query.newer_than = Some(age);
            } else if query.words.len() < 32 {
                query.words.push(lower);
            }
        }
        query
    }

    /// The text for "only this extension". `extension` has no dot.
    pub fn for_extension(extension: &str) -> String {
        if extension.is_empty() {
            "noext".to_string()
        } else {
            format!("ext:{extension}")
        }
    }

    /// The text for "only this category".
    pub fn for_category(category: Category) -> String {
        format!("type:{}", category.short_label().to_ascii_lowercase())
    }

    pub fn is_empty(&self) -> bool {
        *self == Query::default()
    }

    /// The first word to look for in a name, in lower case.
    pub fn first_word(&self) -> Option<&str> {
        self.words.first().map(String::as_str)
    }

    /// Whether it names an extension or a category, which only a file has.
    pub fn asks_for_a_kind(&self) -> bool {
        !self.extensions.is_empty() || !self.categories.is_empty()
    }

    /// Which of the words `name` contains, one bit each. Folders pass theirs
    /// down to what is inside them.
    pub fn words_in(&self, name: &str) -> u32 {
        if self.words.is_empty() {
            return 0;
        }
        // Most names are in lower case already, and this runs once for
        // every file of a scan.
        let lowered;
        let name = if name
            .bytes()
            .any(|byte| byte.is_ascii_uppercase() || !byte.is_ascii())
        {
            lowered = name.to_lowercase();
            &lowered
        } else {
            name
        };
        self.words
            .iter()
            .enumerate()
            .filter(|(_, word)| name.contains(word.as_str()))
            .fold(0, |bits, (index, _)| bits | 1 << index)
    }

    /// Whether a file passes. `inherited` holds the words already found in the
    /// folders above it.
    pub fn accepts(
        &self,
        name: &str,
        size: u64,
        modified: Option<SystemTime>,
        now: SystemTime,
        inherited: u32,
    ) -> bool {
        if self.min_size.is_some_and(|min| size < min)
            || self.max_size.is_some_and(|max| size > max)
        {
            return false;
        }
        if self.older_than.is_some() || self.newer_than.is_some() {
            let Some(age) =
                modified.map(|modified| now.duration_since(modified).unwrap_or_default())
            else {
                return false;
            };
            if self.older_than.is_some_and(|limit| age < limit)
                || self.newer_than.is_some_and(|limit| age > limit)
            {
                return false;
            }
        }
        if !self.extensions.is_empty() || !self.categories.is_empty() {
            let extension = crate::scan::extension_of(name);
            let by_extension = self.extensions.iter().any(|wanted| **wanted == *extension);
            let by_category =
                !self.categories.is_empty() && self.categories.contains(&Category::from_name(name));
            if !by_extension && !by_category {
                return false;
            }
        }
        let all = if self.words.len() == 32 {
            u32::MAX
        } else {
            (1u32 << self.words.len()) - 1
        };
        inherited | self.words_in(name) == all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: SystemTime = SystemTime::UNIX_EPOCH;

    fn now() -> SystemTime {
        NOW + Duration::from_secs(10_000 * DAY)
    }

    fn days_ago(days: u64) -> Option<SystemTime> {
        Some(now() - Duration::from_secs(days * DAY))
    }

    fn passes(query: &str, name: &str, size: u64, modified: Option<SystemTime>) -> bool {
        Query::parse(query).accepts(name, size, modified, now(), 0)
    }

    #[test]
    fn an_empty_line_is_an_empty_query() {
        assert!(Query::parse("").is_empty());
        assert!(Query::parse("   ").is_empty());
        assert!(!Query::parse("a").is_empty());
        assert!(passes("", "anything.bin", 0, None));
    }

    #[test]
    fn words_match_any_part_of_the_name_in_any_case() {
        assert!(passes("holi", "Holiday.MP4", 1, None));
        assert!(passes("holiday mp4", "Holiday.MP4", 1, None));
        assert!(!passes("holiday png", "Holiday.MP4", 1, None));
    }

    #[test]
    fn a_folder_above_can_supply_a_word() {
        let query = Query::parse("node_modules index");
        let from_folder = query.words_in("node_modules");
        assert!(query.accepts("index.js", 1, None, now(), from_folder));
        assert!(!query.accepts("index.js", 1, None, now(), 0));
        assert!(!query.accepts("other.js", 1, None, now(), from_folder));
    }

    #[test]
    fn extensions() {
        assert!(passes("ext:mp4", "a.MP4", 1, None));
        assert!(passes(".mp4", "a.mp4", 1, None));
        assert!(passes("ext:.mp4", "a.mp4", 1, None));
        assert!(!passes("ext:mp4", "a.mkv", 1, None));
        assert!(passes("ext:mp4 ext:mkv", "a.mkv", 1, None));
        assert!(passes("noext", "README", 1, None));
        assert!(!passes("noext", "a.mkv", 1, None));
    }

    #[test]
    fn categories() {
        assert!(passes("type:video", "a.mkv", 1, None));
        assert!(passes("type:vid", "a.mkv", 1, None));
        assert!(!passes("type:video", "a.png", 1, None));
        assert!(passes("type:video type:images", "a.png", 1, None));
        assert!(passes("type:video ext:rs", "main.rs", 1, None));
        // Not a category, so it is a word like any other.
        assert!(passes("type:banana", "my type:banana file", 1, None));
    }

    #[test]
    fn sizes() {
        assert!(passes(">1kb", "a", 1025, None));
        assert!(!passes(">1kb", "a", 1023, None));
        assert!(passes(">=1.5mb", "a", 1_572_864, None));
        assert!(passes("<2gb >1gb", "a", 3 << 29, None));
        assert!(!passes("<2gb >1gb", "a", 3 << 30, None));
        assert!(passes("size:>10", "a", 11, None));
        assert!(passes(">1banana", ">1banana", 0, None));
    }

    #[test]
    fn ages() {
        assert!(passes("older:2y", "a", 1, days_ago(800)));
        assert!(!passes("older:2y", "a", 1, days_ago(700)));
        assert!(passes("newer:30d", "a", 1, days_ago(3)));
        assert!(!passes("newer:30d", "a", 1, days_ago(31)));
        assert!(passes("newer:2w", "a", 1, days_ago(13)));
        assert!(passes("older:6m", "a", 1, days_ago(181)));
        // A file with no date cannot be said to be old or new.
        assert!(!passes("older:2y", "a", 1, None));
    }

    #[test]
    fn the_shorthands_parse_back() {
        assert!(passes(&Query::for_extension("mp4"), "a.mp4", 1, None));
        assert!(passes(&Query::for_extension(""), "README", 1, None));
        for category in Category::ALL {
            let query = Query::parse(&Query::for_category(category));
            assert_eq!(query.categories, [category]);
        }
    }
}
