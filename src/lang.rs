//! The language Estiba speaks. Every text is written in English where it is
//! used, and the English is what a translation is looked up by: `t("Open")`.
//! A text that has no translation is drawn in English. Nothing here knows
//! about GPUI.
//!
//! A language is one file of `assets/lang`, a JSON object from the English
//! text to the translation, and one line of `LANGUAGES`. A translation puts
//! the values of a sentence where it needs them: `{}` takes the next one,
//! `{0}` and `{1}` take them by their place.
//!
//! A sentence that counts something is written twice, for one and for more
//! than one. A language with more forms than those two cannot be written
//! yet.

use std::{
    collections::HashMap,
    fmt::{Display, Write},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

use windows::Win32::Globalization::GetUserDefaultUILanguage;

use crate::{assets::Assets, files::format_count};

/// A text that is translated later, where it is drawn, by handing it to
/// `t`: the name in a table, or a text a struct keeps. It marks the text for
/// the test that looks for what has no translation.
macro_rules! en {
    ($text:literal) => {
        $text
    };
}

/// A sentence with values: `tf!("Renamed {}.", name)`. The values are put in
/// as `{}` writes them, so a number that needs a form is given as text.
macro_rules! tf {
    ($text:literal $(, $value:expr)* $(,)?) => {
        $crate::lang::filled($text, &[$(&$value as &dyn ::std::fmt::Display),*])
    };
}

/// A sentence about a number of things, written for one and for more:
/// `tn!(count, "{} file stayed.", "{} files stayed.")`. The count is the
/// first value, with its thousands apart, and any others follow it.
macro_rules! tn {
    ($count:expr, $one:literal, $many:literal $(, $value:expr)* $(,)?) => {
        $crate::lang::counted(
            $count,
            $one,
            $many,
            &[$(&$value as &dyn ::std::fmt::Display),*],
        )
    };
}

/// A text that says something else in another place, with a note that tells
/// the two apart: `tc!("Marked", "one picture")`. A language file has it as
/// `"Marked|one picture"`, and English draws the text alone.
macro_rules! tc {
    ($text:literal, $note:literal) => {
        $crate::lang::noted($text, concat!($text, "|", $note))
    };
}

pub(crate) use {en, tc, tf, tn};

pub struct Language {
    /// What the settings keep, and the name of its file: `es` is
    /// `assets/lang/es.json`.
    pub code: &'static str,
    /// What it calls itself.
    pub name: &'static str,
    /// The number Windows has for it, whichever country it is spoken in.
    pub windows: u16,
}

/// The languages there are besides English. A new one is its file and a
/// line here.
pub const LANGUAGES: &[Language] = &[Language {
    code: "es",
    name: "Español",
    windows: 0x0A,
}];

/// What the settings keep for English.
pub const ENGLISH: &str = "en";

/// The language in force: 0 is English, and any other is its place in
/// `LANGUAGES` plus one.
static IN_FORCE: AtomicUsize = AtomicUsize::new(0);

type Table = HashMap<&'static str, &'static str>;

static TABLES: OnceLock<Vec<Table>> = OnceLock::new();

fn read(language: &Language) -> Table {
    let Some(file) = Assets::get(&format!("lang/{}.json", language.code)) else {
        return Table::new();
    };
    let said: HashMap<String, String> = serde_json::from_slice(&file.data).unwrap_or_default();
    // Kept for as long as Estiba runs, as the texts in the code are.
    said.into_iter()
        .map(|(english, said)| (&*english.leak(), &*said.leak()))
        .collect()
}

fn table(language: usize) -> Option<&'static Table> {
    TABLES
        .get_or_init(|| LANGUAGES.iter().map(read).collect())
        .get(language.checked_sub(1)?)
}

/// The language a choice gives: 0 for English, or a place in `LANGUAGES`
/// plus one. `choice` is the code the settings keep, and with none it is
/// the language Windows is in, which `windows` is the number of.
pub fn pick(choice: Option<&str>, windows: u16) -> usize {
    let place = match choice {
        Some(code) => LANGUAGES.iter().position(|language| language.code == code),
        // The low ten bits name the language, the rest the country.
        None => LANGUAGES
            .iter()
            .position(|language| language.windows == windows & 0x3FF),
    };
    place.map_or(0, |place| place + 1)
}

/// Puts the language of a choice in force. True when it is another than
/// before, which is when the window has to be drawn again.
pub fn speak(choice: Option<&str>) -> bool {
    let windows = unsafe { GetUserDefaultUILanguage() };
    let language = pick(choice, windows);
    IN_FORCE.swap(language, Ordering::Relaxed) != language
}

/// What the settings dialog offers, in the order it draws them: English,
/// each language by the name it gives itself, and the one Windows is in.
pub fn choices() -> &'static [&'static str] {
    static CHOICES: OnceLock<Vec<&'static str>> = OnceLock::new();
    CHOICES.get_or_init(|| {
        let mut choices = vec!["English"];
        choices.extend(LANGUAGES.iter().map(|language| language.name));
        choices.push(en!("As Windows"));
        choices
    })
}

/// Which of `choices` a code of the settings is.
pub fn choice_of(code: Option<&str>) -> usize {
    match code {
        Some(ENGLISH) => 0,
        Some(code) => LANGUAGES
            .iter()
            .position(|language| language.code == code)
            .map_or(LANGUAGES.len() + 1, |place| place + 1),
        None => LANGUAGES.len() + 1,
    }
}

/// The code the settings keep for one of `choices`.
pub fn code_of(choice: usize) -> Option<String> {
    match choice {
        0 => Some(ENGLISH.to_string()),
        _ => LANGUAGES
            .get(choice - 1)
            .map(|language| language.code.to_string()),
    }
}

/// A text in the language in force, or as it is written when that language
/// has no words for it.
pub fn t(text: &'static str) -> &'static str {
    match IN_FORCE.load(Ordering::Relaxed) {
        0 => text,
        language => table(language)
            .and_then(|table| table.get(text).copied())
            .unwrap_or(text),
    }
}

/// A text in the language in force that is looked up with its note, which
/// is what `noted` has after the text. Use `tc!`.
pub fn noted(text: &'static str, noted: &'static str) -> &'static str {
    match t(noted) {
        said if said == noted => text,
        said => said,
    }
}

/// A sentence in the language in force with its values in it. Use `tf!`.
pub fn filled(template: &'static str, values: &[&dyn Display]) -> String {
    fill(t(template), values)
}

/// A sentence about `count` things, which is its first value, in the
/// language in force. Use `tn!`.
pub fn counted(
    count: impl Count,
    one: &'static str,
    many: &'static str,
    values: &[&dyn Display],
) -> String {
    let count = count.count();
    let counted = format_count(count);
    let mut all: Vec<&dyn Display> = vec![&counted];
    all.extend_from_slice(values);
    fill(t(if count == 1 { one } else { many }), &all)
}

/// A number of things, whichever kind of number the code has it as.
pub trait Count {
    fn count(self) -> u64;
}

impl Count for u64 {
    fn count(self) -> u64 {
        self
    }
}

impl Count for usize {
    fn count(self) -> u64 {
        self as u64
    }
}

impl Count for u32 {
    fn count(self) -> u64 {
        u64::from(self)
    }
}

/// Puts values into a sentence: `{}` is the next one, `{2}` the third. What
/// names no value stays as it is written.
pub fn fill(template: &str, values: &[&dyn Display]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut next = 0;
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            rest = &rest[open..];
            break;
        };
        let place = match &after[..close] {
            "" => {
                next += 1;
                Some(next - 1)
            }
            number => number.parse().ok(),
        };
        match place.and_then(|place| values.get(place)) {
            Some(value) => {
                let _ = write!(out, "{value}");
            }
            None => out.push_str(&rest[open..open + close + 2]),
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, fs, path::Path};

    use super::*;
    use crate::commands::COMMANDS;

    #[test]
    fn values_go_where_a_sentence_puts_them() {
        assert_eq!(fill("{} of {}", &[&1, &"two"]), "1 of two");
        assert_eq!(fill("{1} de {0}", &[&1, &"two"]), "two de 1");
        assert_eq!(fill("{0}, {0} and {}", &[&"a", &"b"]), "a, a and a");
        assert_eq!(fill("no values", &[&1]), "no values");
        // What names no value is left to be seen.
        assert_eq!(fill("{} and {}", &[&1]), "1 and {}");
        assert_eq!(fill("{name} {", &[&1]), "{name} {");
    }

    #[test]
    fn english_is_drawn_as_it_is_written() {
        // The tests run in English: nothing here puts another in force.
        assert_eq!(t("Open"), "Open");
        assert_eq!(tf!("Renamed {}.", "a.txt"), "Renamed a.txt.");
        assert_eq!(tn!(1u64, "{} file", "{} files"), "1 file");
        assert_eq!(tn!(2100usize, "{} file", "{} files"), "2,100 files");
        assert_eq!(tn!(2u32, "{} of {}", "{} of {}", "five"), "2 of five");
        assert_eq!(tc!("Marked", "one picture"), "Marked");
    }

    #[test]
    fn a_choice_gives_its_language_and_windows_gives_its_own() {
        let spanish = LANGUAGES
            .iter()
            .position(|language| language.code == "es")
            .unwrap()
            + 1;
        assert_eq!(pick(Some("en"), 0x0C0A), 0);
        assert_eq!(pick(Some("es"), 0x0409), spanish);
        // Spanish of Spain, of Mexico, and English of the United States.
        assert_eq!(pick(None, 0x0C0A), spanish);
        assert_eq!(pick(None, 0x080A), spanish);
        assert_eq!(pick(None, 0x0409), 0);
        // A language there is no file for, chosen or of Windows.
        assert_eq!(pick(Some("xx"), 0x0C0A), 0);
        assert_eq!(pick(None, 0x0407), 0);
    }

    #[test]
    fn the_choices_of_the_settings_are_kept_and_read_back() {
        let choices = choices();
        assert_eq!(choices.first(), Some(&"English"));
        assert_eq!(choices.last(), Some(&"As Windows"));
        assert_eq!(choices.len(), LANGUAGES.len() + 2);
        for choice in 0..choices.len() {
            assert_eq!(choice_of(code_of(choice).as_deref()), choice);
        }
        assert_eq!(code_of(choices.len() - 1), None);
        // A code no file answers to goes as Windows does.
        assert_eq!(choice_of(Some("xx")), choices.len() - 1);
    }

    /// A text of the code as it is when the program runs, and where the
    /// code goes on after it.
    fn literal(source: &str, from: usize) -> Option<(String, usize)> {
        let mut letters = source[from..].char_indices().peekable();
        let (_, '"') = letters.next()? else {
            return None;
        };
        let mut text = String::new();
        while let Some((at, letter)) = letters.next() {
            match letter {
                '"' => return Some((text, from + at + 1)),
                '\\' => match letters.next()?.1 {
                    'n' => text.push('\n'),
                    't' => text.push('\t'),
                    'u' => {
                        let mut code = String::new();
                        for (_, digit) in letters.by_ref() {
                            match digit {
                                '{' => {}
                                '}' => break,
                                digit => code.push(digit),
                            }
                        }
                        text.push(char::from_u32(u32::from_str_radix(&code, 16).ok()?)?);
                    }
                    '\n' => {
                        while letters.peek().is_some_and(|(_, next)| next.is_whitespace()) {
                            letters.next();
                        }
                    }
                    other => text.push(other),
                },
                other => text.push(other),
            }
        }
        None
    }

    /// The code without its comments and without its tests.
    fn code(source: &str) -> String {
        let source = source.split("#[cfg(test)]\nmod tests").next().unwrap_or("");
        let letters: Vec<char> = source.chars().collect();
        let mut code = String::with_capacity(source.len());
        let mut at = 0;
        let mut in_text = false;
        while at < letters.len() {
            let letter = letters[at];
            let next = letters.get(at + 1).copied();
            if in_text {
                code.push(letter);
                if letter == '\\' {
                    code.extend(next);
                    at += 1;
                } else if letter == '"' {
                    in_text = false;
                }
            } else if letter == '/' && next == Some('/') {
                while at < letters.len() && letters[at] != '\n' {
                    at += 1;
                }
                continue;
            } else if letter == '\'' && next == Some('\\') {
                // A letter written with a backslash: `'\''`, `'\n'`.
                let end = (at + 3..letters.len())
                    .find(|&end| letters[end] == '\'')
                    .unwrap_or(at);
                code.extend(&letters[at..=end]);
                at = end;
            } else if letter == '\'' && letters.get(at + 2) == Some(&'\'') {
                code.extend(&letters[at..at + 3]);
                at += 2;
            } else {
                in_text = letter == '"';
                code.push(letter);
            }
            at += 1;
        }
        code
    }

    /// Every text the code hands to `t`, `tf!`, `tn!`, `en!`, `tc!` or
    /// `plural`, as a language file has it.
    fn texts_of(source: &str) -> Vec<String> {
        let source = code(source);
        let mut found = Vec::new();
        // The name of what takes the text, and how many texts it takes
        // after how many other values.
        for (call, skipped, taken) in [
            ("t(", 0, 1),
            ("tf!(", 0, 1),
            ("en!(", 0, 1),
            ("tn!(", 1, 2),
            ("plural(", 1, 2),
            ("tc!(", 0, 2),
        ] {
            let mut from = 0;
            while let Some(at) = source[from..].find(call) {
                let start = from + at;
                from = start + call.len();
                let part_of_a_name = source[..start]
                    .chars()
                    .next_back()
                    .is_some_and(|before| before.is_alphanumeric() || before == '_');
                if part_of_a_name {
                    continue;
                }
                let mut at = from;
                for _ in 0..skipped {
                    // The first value is a count, which has no comma of its
                    // own outside brackets in this code.
                    let mut depth = 0;
                    for (offset, letter) in source[at..].char_indices() {
                        match letter {
                            '(' | '[' => depth += 1,
                            ')' | ']' if depth > 0 => depth -= 1,
                            ',' | ')' if depth == 0 => {
                                at += offset + 1;
                                break;
                            }
                            _ => {}
                        }
                    }
                }
                let mut taken_here = Vec::new();
                for _ in 0..taken {
                    at += source[at..].len() - source[at..].trim_start().len();
                    let Some((text, after)) = literal(&source, at) else {
                        break;
                    };
                    taken_here.push(text);
                    at = after;
                    at += source[at..].len() - source[at..].trim_start().len();
                    if source[at..].starts_with(',') {
                        at += 1;
                    }
                }
                // A text and its note are one line of a language file.
                if call == "tc!(" {
                    found.push(taken_here.join("|"));
                } else {
                    found.extend(taken_here);
                }
            }
        }
        found
    }

    fn texts_of_the_code() -> BTreeSet<String> {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut texts = BTreeSet::new();
        for file in fs::read_dir(folder).unwrap() {
            let path = file.unwrap().path();
            if path.extension().is_some_and(|extension| extension == "rs") {
                texts.extend(texts_of(&fs::read_to_string(path).unwrap()));
            }
        }
        // The names of the commands are a table of their own.
        texts.extend(COMMANDS.iter().map(|command| command.name.to_string()));
        texts
    }

    /// The places a sentence has for values, as numbers: `{}` counts up.
    fn places(text: &str) -> BTreeSet<usize> {
        let mut places = BTreeSet::new();
        let mut next = 0;
        let mut rest = text;
        while let Some(open) = rest.find('{') {
            let after = &rest[open + 1..];
            let Some(close) = after.find('}') else {
                break;
            };
            match &after[..close] {
                "" => {
                    places.insert(next);
                    next += 1;
                }
                number => {
                    places.extend(number.parse::<usize>().ok());
                }
            }
            rest = &after[close + 1..];
        }
        places
    }

    #[test]
    fn the_texts_of_the_code_are_found() {
        let source = "fn a() { let x = t(\"One\"); let y = tf!(\n    \"Two {} \\\n     lines\\u{2026}\", x);\n\
                      format(\"no\"); plural(count(a, b), \"file\", \"files\");\n\
                      tn!(n, \"{} left.\", \"{} \\\"left\\\".\"); // t(\"in a comment\")\n\
                      const A: &str = en!(\"Later\"); tc!(\"Marked\", \"one picture\"); }\n\
                      #[cfg(test)]\nmod tests { t(\"Test\") }";
        assert_eq!(
            texts_of(source),
            [
                "One",
                "Two {} lines\u{2026}",
                "Later",
                "{} left.",
                "{} \"left\".",
                "file",
                "files",
                "Marked|one picture"
            ]
        );
    }

    #[test]
    fn every_language_has_every_text_and_nothing_else() {
        let texts = texts_of_the_code();
        assert!(texts.len() > 100, "the texts of the code were not found");
        for (place, language) in LANGUAGES.iter().enumerate() {
            let table = table(place + 1).unwrap();
            assert!(!table.is_empty(), "{}.json is not there", language.code);
            let missing: Vec<&String> = texts
                .iter()
                .filter(|text| !table.contains_key(text.as_str()))
                .collect();
            assert!(
                missing.is_empty(),
                "{}.json has no words for: {missing:#?}",
                language.code
            );
            let unused: Vec<&&str> = table
                .keys()
                .filter(|english| !texts.contains(**english))
                .collect();
            assert!(
                unused.is_empty(),
                "{}.json has words for what the code no longer says: {unused:#?}",
                language.code
            );
        }
    }

    #[test]
    fn a_translation_has_the_values_of_its_text() {
        for (place, language) in LANGUAGES.iter().enumerate() {
            for (english, said) in table(place + 1).unwrap() {
                assert!(!said.trim().is_empty(), "{english:?} says nothing");
                assert_eq!(
                    places(english),
                    places(said),
                    "{}.json, {english:?}: {said:?}",
                    language.code
                );
            }
        }
    }
}
