//! The colours of code in a text preview. A language is a row in a table of
//! its words and its delimiters, read by one small lexer. It is no parser: it
//! only has to be right about where a token starts and ends.

use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Keyword,
    Type,
    Str,
    Comment,
    Number,
    Function,
    Macro,
}

/// A stretch of a line, in bytes, and what it is.
pub type Span = (Range<usize>, Kind);

pub struct Language {
    pub name: &'static str,
    /// Extensions in lower case, and whole file names for files without one.
    files: &'static [&'static str],
    shape: Shape,
}

enum Shape {
    Code(Code),
    Markup,
    Markdown,
}

#[derive(Clone, Copy)]
struct Code {
    /// Words separated by spaces.
    keywords: &'static str,
    types: &'static str,
    line_comments: &'static [&'static str],
    block_comment: Option<(&'static str, &'static str)>,
    quotes: &'static [Quote],
    /// Words match whatever their case, as in SQL.
    any_case: bool,
    /// A word that starts with a capital names a type.
    capital_types: bool,
    /// `name!` is a macro.
    bang: bool,
    /// `#[...]` is an attribute.
    attributes: bool,
    /// A line that starts with `#` is a directive.
    directives: bool,
    /// `r#"..."#` is a string that ends where its hashes match.
    raw_strings: bool,
    /// `'a` is a lifetime, and only `'a'` is text.
    lifetimes: bool,
    /// Characters that mark a variable or a decorator: `$name`, `@name`.
    sigils: &'static str,
    /// What follows a name that is a key: `:` in YAML, `=` in TOML.
    key: Option<char>,
    /// `[name]` alone on a line is a heading.
    sections: bool,
    /// Characters a word may hold besides letters, digits and `_`.
    word_extra: &'static str,
    /// A quote inside a word is an apostrophe, as in YAML.
    shy_quotes: bool,
}

#[derive(Clone, Copy)]
struct Quote {
    open: &'static str,
    close: &'static str,
    escapes: bool,
    /// Whether the text may run over several lines.
    lines: bool,
}

const fn quote(mark: &'static str, lines: bool) -> Quote {
    Quote {
        open: mark,
        close: mark,
        escapes: true,
        lines,
    }
}

const DOUBLE: Quote = quote("\"", false);
const SINGLE: Quote = quote("'", false);
const BACKTICK: Quote = quote("`", true);
const TRIPLE_DOUBLE: Quote = quote("\"\"\"", true);
const TRIPLE_SINGLE: Quote = quote("'''", true);
const LITERAL: Quote = Quote {
    escapes: false,
    ..SINGLE
};

const PLAIN: Code = Code {
    keywords: "",
    types: "",
    line_comments: &[],
    block_comment: None,
    quotes: &[DOUBLE, SINGLE],
    any_case: false,
    capital_types: false,
    bang: false,
    attributes: false,
    directives: false,
    raw_strings: false,
    lifetimes: false,
    sigils: "",
    key: None,
    sections: false,
    word_extra: "",
    shy_quotes: false,
};

const SLASHES: Code = Code {
    line_comments: &["//"],
    block_comment: Some(("/*", "*/")),
    capital_types: true,
    ..PLAIN
};

const HASHES: Code = Code {
    line_comments: &["#"],
    ..PLAIN
};

const SETTINGS: Code = Code {
    line_comments: &["#", ";"],
    quotes: &[DOUBLE],
    keywords: "true false yes no on off",
    key: Some('='),
    sections: true,
    word_extra: "-.",
    shy_quotes: true,
    ..PLAIN
};

const C_WORDS: &str = "auto break case const continue default do else enum extern for goto if \
     inline register restrict return sizeof static struct switch typedef union volatile while";
const C_TYPES: &str = "bool char double float int long short signed unsigned void size_t \
     ssize_t wchar_t int8_t int16_t int32_t int64_t uint8_t uint16_t uint32_t uint64_t";
const JS_WORDS: &str = "async await break case catch class const continue debugger default \
     delete do else export extends false finally for from function if import in instanceof let \
     new null of return static super switch this throw true try typeof undefined var void while \
     with yield";
const JS_QUOTES: &[Quote] = &[DOUBLE, SINGLE, BACKTICK];

const fn code(name: &'static str, files: &'static [&'static str], code: Code) -> Language {
    Language {
        name,
        files,
        shape: Shape::Code(code),
    }
}

static LANGUAGES: &[Language] = &[
    code(
        "Rust",
        &["rs"],
        Code {
            keywords: "as async await break const continue crate dyn else enum extern false fn \
                 for if impl in let loop match mod move mut pub ref return self Self static \
                 struct super trait true type unsafe use where while",
            types: "bool char str u8 u16 u32 u64 u128 usize i8 i16 i32 i64 i128 isize f32 f64",
            quotes: &[quote("\"", true), SINGLE],
            bang: true,
            attributes: true,
            raw_strings: true,
            lifetimes: true,
            ..SLASHES
        },
    ),
    code(
        "Python",
        &["py", "pyw", "pyi"],
        Code {
            keywords: "and as assert async await break case class continue def del elif else \
                 except False finally for from global if import in is lambda match None \
                 nonlocal not or pass raise return True try while with yield",
            types: "bool bytes dict float int list object set str tuple",
            quotes: &[TRIPLE_DOUBLE, TRIPLE_SINGLE, DOUBLE, SINGLE],
            capital_types: true,
            sigils: "@",
            ..HASHES
        },
    ),
    code(
        "JavaScript",
        &["js", "mjs", "cjs", "jsx"],
        Code {
            keywords: JS_WORDS,
            quotes: JS_QUOTES,
            sigils: "@",
            word_extra: "$",
            ..SLASHES
        },
    ),
    code(
        "TypeScript",
        &["ts", "mts", "cts", "tsx"],
        Code {
            keywords: "abstract as async await break case catch class const continue debugger \
                 declare default delete do else enum export extends false finally for from \
                 function if implements import in instanceof interface keyof let namespace new \
                 null of private protected public readonly return satisfies static super switch \
                 this throw true try type typeof undefined var void while with yield",
            types: "any bigint boolean never number object string symbol unknown",
            quotes: JS_QUOTES,
            sigils: "@",
            word_extra: "$",
            ..SLASHES
        },
    ),
    code(
        "JSON",
        &["json", "jsonc", "webmanifest", "code-workspace"],
        Code {
            keywords: "true false null",
            quotes: &[DOUBLE],
            capital_types: false,
            key: Some(':'),
            ..SLASHES
        },
    ),
    code(
        "TOML",
        &["toml", "cargo.lock"],
        Code {
            line_comments: &["#"],
            quotes: &[TRIPLE_DOUBLE, TRIPLE_SINGLE, DOUBLE, LITERAL],
            keywords: "true false",
            ..SETTINGS
        },
    ),
    code(
        "YAML",
        &["yaml", "yml"],
        Code {
            line_comments: &["#"],
            quotes: &[DOUBLE, LITERAL],
            keywords: "true false null yes no on off",
            key: Some(':'),
            sections: false,
            ..SETTINGS
        },
    ),
    code(
        "Settings",
        &[
            "ini",
            "cfg",
            "conf",
            "properties",
            "env",
            "editorconfig",
            "gitconfig",
            "gitignore",
            "gitattributes",
            "npmrc",
            "desktop",
            "inf",
            "reg",
        ],
        SETTINGS,
    ),
    code(
        "C",
        &["c", "h"],
        Code {
            keywords: C_WORDS,
            types: C_TYPES,
            directives: true,
            ..SLASHES
        },
    ),
    code(
        "C++",
        &["cpp", "cc", "cxx", "hpp", "hh", "hxx", "ino"],
        Code {
            keywords: "alignas alignof auto break case catch class concept const consteval \
                 constexpr const_cast continue co_await co_return co_yield decltype default \
                 delete do dynamic_cast else enum explicit export extern false final for friend \
                 goto if inline mutable namespace new noexcept nullptr operator override private \
                 protected public reinterpret_cast requires return sizeof static static_assert \
                 static_cast struct switch template this throw true try typedef typeid typename \
                 union using virtual volatile while",
            types: C_TYPES,
            directives: true,
            ..SLASHES
        },
    ),
    code(
        "C#",
        &["cs", "csx"],
        Code {
            keywords: "abstract as async await base break case catch checked class const \
                 continue default delegate do else enum event explicit extern false finally \
                 fixed for foreach get goto if implicit in interface internal is lock namespace \
                 new null operator out override params partial private protected public \
                 readonly record ref return sealed set sizeof stackalloc static struct switch \
                 this throw true try typeof unchecked unsafe using var virtual void volatile \
                 when where while yield",
            types: "bool byte char decimal double float int long object sbyte short string \
                 uint ulong ushort",
            directives: true,
            ..SLASHES
        },
    ),
    code(
        "Java",
        &["java"],
        Code {
            keywords: "abstract assert break case catch class const continue default do else \
                 enum extends false final finally for goto if implements import instanceof \
                 interface native new null package private protected public record return \
                 static strictfp super switch synchronized this throw throws transient true try \
                 var void volatile while yield",
            types: "boolean byte char double float int long short",
            sigils: "@",
            ..SLASHES
        },
    ),
    code(
        "Kotlin",
        &["kt", "kts"],
        Code {
            keywords: "abstract as break by catch class companion const constructor continue \
                 data do else enum false final finally for fun if import in init interface \
                 internal is lateinit null object open operator override package private \
                 protected public return sealed super suspend this throw true try typealias val \
                 var when while",
            quotes: &[TRIPLE_DOUBLE, DOUBLE, SINGLE],
            sigils: "@",
            ..SLASHES
        },
    ),
    code(
        "Go",
        &["go"],
        Code {
            keywords: "break case chan const continue default defer else fallthrough false for \
                 func go goto if import interface map nil package range return select struct \
                 switch true type var",
            types: "any bool byte complex64 complex128 error float32 float64 int int8 int16 \
                 int32 int64 rune string uint uint8 uint16 uint32 uint64 uintptr",
            quotes: &[
                DOUBLE,
                SINGLE,
                Quote {
                    escapes: false,
                    ..BACKTICK
                },
            ],
            ..SLASHES
        },
    ),
    code(
        "Swift",
        &["swift"],
        Code {
            keywords: "actor as associatedtype async await break case catch class continue \
                 default defer deinit do else enum extension fallthrough false fileprivate for \
                 func guard if import in init inout internal is let nil open operator private \
                 protocol public repeat rethrows return self Self static struct subscript super \
                 switch throw throws true try typealias var where while",
            quotes: &[TRIPLE_DOUBLE, DOUBLE],
            sigils: "@",
            ..SLASHES
        },
    ),
    code(
        "PHP",
        &["php"],
        Code {
            keywords: "abstract and array as break callable case catch class clone const \
                 continue declare default do echo else elseif empty enum extends false final \
                 finally fn for foreach function global if implements include instanceof \
                 interface isset list match namespace new null or print private protected \
                 public readonly require return static switch throw trait true try unset use \
                 var while xor yield",
            types: "bool float int iterable mixed object string void",
            line_comments: &["//", "#"],
            sigils: "$",
            ..SLASHES
        },
    ),
    code(
        "Ruby",
        &["rb", "rake", "gemspec", "gemfile", "rakefile"],
        Code {
            keywords: "alias and begin break case class def defined do else elsif end ensure \
                 false for if in module next nil not or redo rescue retry return self super \
                 then true undef unless until when while yield require",
            capital_types: true,
            sigils: "@$",
            ..HASHES
        },
    ),
    code(
        "Lua",
        &["lua"],
        Code {
            keywords: "and break do else elseif end false for function goto if in local nil \
                 not or repeat return then true until while",
            line_comments: &["--"],
            block_comment: Some(("--[[", "]]")),
            ..PLAIN
        },
    ),
    code(
        "SQL",
        &["sql"],
        Code {
            keywords: "add all alter and as asc begin between by case check column commit \
                 constraint create cross database default delete desc distinct drop else end \
                 exists false foreign from full group having if in index inner insert into is \
                 join key left like limit not null offset on or order outer primary references \
                 right rollback select set table then transaction true union unique update \
                 values view when where with",
            types: "bigint binary bit blob boolean char date datetime decimal double float \
                 int integer json numeric real smallint text time timestamp tinyint uuid \
                 varchar",
            line_comments: &["--"],
            block_comment: Some(("/*", "*/")),
            quotes: &[LITERAL, DOUBLE],
            any_case: true,
            ..PLAIN
        },
    ),
    code(
        "Shell",
        &[
            "sh",
            "bash",
            "zsh",
            "fish",
            "bashrc",
            "zshrc",
            "profile",
            "bash_profile",
        ],
        Code {
            keywords: "case do done elif else esac export fi for function if in local return \
                 select then until while",
            quotes: &[DOUBLE, LITERAL, BACKTICK],
            sigils: "$",
            ..HASHES
        },
    ),
    code(
        "PowerShell",
        &["ps1", "psm1", "psd1"],
        Code {
            keywords: "begin break catch class continue do else elseif end enum exit filter \
                 finally for foreach function if in param process return switch throw trap try \
                 until using while",
            block_comment: Some(("<#", "#>")),
            quotes: &[
                Quote {
                    escapes: false,
                    lines: true,
                    ..DOUBLE
                },
                Quote {
                    lines: true,
                    ..LITERAL
                },
            ],
            any_case: true,
            sigils: "$",
            word_extra: "-",
            ..HASHES
        },
    ),
    code(
        "Batch",
        &["bat", "cmd"],
        Code {
            keywords: "call do echo else endlocal exit for goto if in not pause set setlocal \
                 shift start",
            line_comments: &["::", "rem ", "REM ", "Rem "],
            quotes: &[Quote {
                escapes: false,
                ..DOUBLE
            }],
            any_case: true,
            ..PLAIN
        },
    ),
    code(
        "CSS",
        &["css", "scss", "less"],
        Code {
            block_comment: Some(("/*", "*/")),
            line_comments: &[],
            capital_types: false,
            sigils: "@$",
            key: Some(':'),
            word_extra: "-",
            ..SLASHES
        },
    ),
    code(
        "Dockerfile",
        &["dockerfile", "containerfile"],
        Code {
            keywords: "ADD ARG AS CMD COPY ENTRYPOINT ENV EXPOSE FROM HEALTHCHECK LABEL \
                 ONBUILD RUN SHELL STOPSIGNAL USER VOLUME WORKDIR",
            sigils: "$",
            ..HASHES
        },
    ),
    code(
        "Makefile",
        &["mk", "makefile", "gnumakefile"],
        Code {
            keywords: "define else endef endif export ifdef ifeq ifndef ifneq include override \
                 unexport vpath",
            sigils: "$",
            ..HASHES
        },
    ),
    Language {
        name: "HTML",
        files: &["html", "htm", "xhtml", "vue", "svelte"],
        shape: Shape::Markup,
    },
    Language {
        name: "XML",
        files: &[
            "xml", "xaml", "xsd", "xsl", "xslt", "plist", "csproj", "vbproj", "vcxproj", "fsproj",
            "props", "targets", "resx", "manifest", "nuspec", "config", "rss", "atom", "svg",
        ],
        shape: Shape::Markup,
    },
    Language {
        name: "Markdown",
        files: &["md", "markdown", "mdx"],
        shape: Shape::Markdown,
    },
];

/// The language a file is written in, going by its name. Text with no
/// language gets none, and is shown as it is.
pub fn language(file_name: &str) -> Option<&'static Language> {
    let lower = file_name.to_lowercase();
    let key = match lower.rsplit_once('.') {
        Some((_, extension)) if lower != "cargo.lock" => extension,
        _ => lower.as_str(),
    };
    LANGUAGES
        .iter()
        .find(|language| language.files.contains(&key))
}

/// What a line starts inside of, left open by the lines before it.
#[derive(Clone, Default)]
pub enum Carry {
    #[default]
    Nothing,
    Comment(&'static str),
    Text {
        close: String,
        escapes: bool,
    },
    Tag,
    Fence,
}

impl Language {
    /// The spans of each line, in order and never overlapping. What is not
    /// in a span keeps the colour of plain text.
    #[cfg(test)]
    pub fn highlight<S: AsRef<str>>(&self, lines: &[S]) -> Vec<Vec<Span>> {
        self.highlight_on(lines, &mut Carry::Nothing)
    }

    /// The same for lines that follow others: `carry` is what those left
    /// open, and it is left as these lines leave it.
    pub fn highlight_on<S: AsRef<str>>(&self, lines: &[S], carry: &mut Carry) -> Vec<Vec<Span>> {
        lines
            .iter()
            .map(|line| {
                let line = line.as_ref();
                let mut spans = Vec::new();
                match &self.shape {
                    Shape::Code(code) => code.line(line, carry, &mut spans),
                    Shape::Markup => markup_line(line, carry, &mut spans),
                    Shape::Markdown => markdown_line(line, carry, &mut spans),
                }
                spans
            })
            .collect()
    }
}

fn starts_word(ch: char) -> bool {
    ch.is_alphabetic() || ch == '_'
}

/// Where the word that starts at `from` ends.
fn word_end(line: &str, from: usize, extra: &str) -> usize {
    line[from..]
        .char_indices()
        .find(|(_, ch)| !(ch.is_alphanumeric() || *ch == '_' || extra.contains(*ch)))
        .map_or(line.len(), |(at, _)| from + at)
}

/// Where the text that is open at `from` closes, past its closing mark.
fn text_end(line: &str, from: usize, close: &str, escapes: bool) -> Option<usize> {
    let mut at = from;
    while at < line.len() {
        let rest = &line[at..];
        if rest.starts_with(close) {
            return Some(at + close.len());
        }
        let mut chars = rest.chars();
        let ch = chars.next()?;
        at += ch.len_utf8();
        if escapes
            && ch == '\\'
            && let Some(escaped) = chars.next()
        {
            at += escaped.len_utf8();
        }
    }
    None
}

fn number_end(line: &str, from: usize) -> usize {
    let mut end = from;
    let mut chars = line[from..].chars().peekable();
    while let Some(ch) = chars.next() {
        let part = ch.is_ascii_alphanumeric()
            || ch == '_'
            || (ch == '.' && chars.peek().is_some_and(char::is_ascii_digit));
        if !part {
            break;
        }
        end += ch.len_utf8();
    }
    end
}

/// The mark that closes a raw string of Rust that opens at the start of
/// `rest`, and how long its opening is.
fn raw_open(rest: &str) -> Option<(usize, String)> {
    let after = rest.strip_prefix("br").or_else(|| rest.strip_prefix('r'))?;
    let hashes = after.bytes().take_while(|byte| *byte == b'#').count();
    after[hashes..].starts_with('"').then(|| {
        (
            rest.len() - after.len() + hashes + 1,
            format!("\"{}", "#".repeat(hashes)),
        )
    })
}

impl Code {
    fn has(&self, words: &str, word: &str) -> bool {
        words.split_ascii_whitespace().any(|known| {
            if self.any_case {
                known.eq_ignore_ascii_case(word)
            } else {
                known == word
            }
        })
    }

    fn is_key(&self, after: &str) -> bool {
        match self.key {
            Some(':') => after
                .strip_prefix(':')
                .is_some_and(|rest| rest.chars().next().is_none_or(char::is_whitespace)),
            Some(mark) => {
                let rest = after.trim_start();
                rest.starts_with(mark) && !rest[mark.len_utf8()..].starts_with(mark)
            }
            None => false,
        }
    }

    fn line(&self, line: &str, carry: &mut Carry, spans: &mut Vec<Span>) {
        let mut at = 0;
        match std::mem::replace(carry, Carry::Nothing) {
            Carry::Comment(close) => match line.find(close) {
                Some(found) => {
                    at = found + close.len();
                    spans.push((0..at, Kind::Comment));
                }
                None => {
                    spans.push((0..line.len(), Kind::Comment));
                    *carry = Carry::Comment(close);
                    return;
                }
            },
            Carry::Text { close, escapes } => match text_end(line, 0, &close, escapes) {
                Some(end) => {
                    at = end;
                    spans.push((0..at, Kind::Str));
                }
                None => {
                    spans.push((0..line.len(), Kind::Str));
                    *carry = Carry::Text { close, escapes };
                    return;
                }
            },
            _ => {}
        }

        let trimmed = line.trim();
        if self.sections
            && at == 0
            && trimmed.starts_with('[')
            && trimmed.ends_with(']')
            && !trimmed.contains([',', '='])
        {
            let start = line.len() - line.trim_start().len();
            spans.push((start..start + trimmed.len(), Kind::Type));
            return;
        }

        while at < line.len() {
            let rest = &line[at..];
            let Some(ch) = rest.chars().next() else { break };
            let before = line[..at].chars().next_back();
            let after_space = before.is_none_or(char::is_whitespace);

            if let Some((open, close)) = self.block_comment
                && rest.starts_with(open)
            {
                match rest[open.len()..].find(close) {
                    Some(found) => {
                        let end = at + open.len() + found + close.len();
                        spans.push((at..end, Kind::Comment));
                        at = end;
                        continue;
                    }
                    None => {
                        spans.push((at..line.len(), Kind::Comment));
                        *carry = Carry::Comment(close);
                        return;
                    }
                }
            }
            // `#` and `;` mean other things inside a word, and `rem` is a
            // word of its own.
            if self.line_comments.iter().any(|mark| {
                rest.starts_with(mark)
                    && (after_space || (mark.len() > 1 && !mark.starts_with(starts_word)))
            }) {
                spans.push((at..line.len(), Kind::Comment));
                return;
            }
            if self.attributes && (rest.starts_with("#[") || rest.starts_with("#![")) {
                let mut depth = 0;
                let end = rest
                    .char_indices()
                    .find(|(_, ch)| {
                        match ch {
                            '[' => depth += 1,
                            ']' => depth -= 1,
                            _ => {}
                        }
                        *ch == ']' && depth == 0
                    })
                    .map_or(line.len(), |(found, _)| at + found + 1);
                spans.push((at..end, Kind::Macro));
                at = end;
                continue;
            }
            if self.directives && ch == '#' && line[..at].trim().is_empty() {
                let name = at + 1 + (rest[1..].len() - rest[1..].trim_start().len());
                let end = word_end(line, name, "");
                spans.push((at..end, Kind::Macro));
                at = end;
                continue;
            }
            if self.raw_strings
                && !before.is_some_and(|ch| ch.is_alphanumeric() || ch == '_')
                && let Some((opening, close)) = raw_open(rest)
            {
                match text_end(line, at + opening, &close, false) {
                    Some(end) => {
                        spans.push((at..end, Kind::Str));
                        at = end;
                        continue;
                    }
                    None => {
                        spans.push((at..line.len(), Kind::Str));
                        *carry = Carry::Text {
                            close,
                            escapes: false,
                        };
                        return;
                    }
                }
            }
            if let Some(quote) = self
                .quotes
                .iter()
                .find(|quote| rest.starts_with(quote.open))
            {
                let apostrophe = (self.shy_quotes && before.is_some_and(char::is_alphanumeric))
                    || (self.lifetimes && quote.open == "'" && !is_char(rest));
                if apostrophe {
                    at += quote.open.len();
                    continue;
                }
                match text_end(line, at + quote.open.len(), quote.close, quote.escapes) {
                    Some(end) => {
                        let kind = if self.is_key(&line[end..]) {
                            Kind::Function
                        } else {
                            Kind::Str
                        };
                        spans.push((at..end, kind));
                        at = end;
                        continue;
                    }
                    None => {
                        spans.push((at..line.len(), Kind::Str));
                        if quote.lines {
                            *carry = Carry::Text {
                                close: quote.close.to_string(),
                                escapes: quote.escapes,
                            };
                        }
                        return;
                    }
                }
            }
            if ch.is_ascii_digit() {
                let end = number_end(line, at);
                spans.push((at..end, Kind::Number));
                at = end;
                continue;
            }

            let sigil = self.sigils.contains(ch)
                && rest[ch.len_utf8()..]
                    .chars()
                    .next()
                    .is_some_and(starts_word);
            if sigil || starts_word(ch) {
                let name = if sigil { at + ch.len_utf8() } else { at };
                let mut end = word_end(line, name, self.word_extra);
                let word = &line[name..end];
                let after = &line[end..];
                let kind = if sigil {
                    Some(Kind::Macro)
                } else if self.bang && after.starts_with('!') && !after.starts_with("!=") {
                    end += 1;
                    Some(Kind::Macro)
                } else if self.is_key(after) {
                    Some(Kind::Function)
                } else if self.has(self.keywords, word) {
                    Some(Kind::Keyword)
                } else if self.has(self.types, word)
                    || (self.capital_types
                        && word.starts_with(char::is_uppercase)
                        && word.contains(char::is_lowercase))
                {
                    Some(Kind::Type)
                } else if after.starts_with('(') {
                    Some(Kind::Function)
                } else {
                    None
                };
                if let Some(kind) = kind {
                    spans.push((at..end, kind));
                }
                at = end;
                continue;
            }
            at += ch.len_utf8();
        }
    }
}

/// Whether the `'` at the start of `rest` opens a character, not a lifetime.
fn is_char(rest: &str) -> bool {
    let mut chars = rest[1..].chars();
    match chars.next() {
        Some('\\') => true,
        Some(_) => chars.next() == Some('\''),
        None => false,
    }
}

fn markup_line(line: &str, carry: &mut Carry, spans: &mut Vec<Span>) {
    let mut at = 0;
    let mut in_tag = false;
    match std::mem::replace(carry, Carry::Nothing) {
        Carry::Comment(close) => match line.find(close) {
            Some(found) => {
                at = found + close.len();
                spans.push((0..at, Kind::Comment));
            }
            None => {
                spans.push((0..line.len(), Kind::Comment));
                *carry = Carry::Comment(close);
                return;
            }
        },
        Carry::Tag => in_tag = true,
        _ => {}
    }
    while at < line.len() {
        let rest = &line[at..];
        let Some(ch) = rest.chars().next() else { break };
        if !in_tag {
            let Some(found) = rest.find('<') else { break };
            at += found;
            let rest = &line[at..];
            if rest.starts_with("<!--") {
                match rest.find("-->") {
                    Some(found) => {
                        spans.push((at..at + found + 3, Kind::Comment));
                        at += found + 3;
                    }
                    None => {
                        spans.push((at..line.len(), Kind::Comment));
                        *carry = Carry::Comment("-->");
                        return;
                    }
                }
                continue;
            }
            let name =
                at + 1 + rest[1..].len() - rest[1..].trim_start_matches(['/', '!', '?']).len();
            let end = word_end(line, name, "-:.");
            if end == name {
                at += 1;
                continue;
            }
            spans.push((name..end, Kind::Keyword));
            at = end;
            in_tag = true;
            continue;
        }
        match ch {
            '>' => {
                in_tag = false;
                at += 1;
            }
            '"' | '\'' => {
                let end = text_end(line, at + 1, &rest[..1], false).unwrap_or(line.len());
                spans.push((at..end, Kind::Str));
                at = end;
            }
            ch if starts_word(ch) => {
                let end = word_end(line, at, "-:.");
                spans.push((at..end, Kind::Function));
                at = end;
            }
            ch => at += ch.len_utf8(),
        }
    }
    if in_tag {
        *carry = Carry::Tag;
    }
}

fn markdown_line(line: &str, carry: &mut Carry, spans: &mut Vec<Span>) {
    let text = line.trim_start();
    let start = line.len() - text.len();
    let fence = text.starts_with("```") || text.starts_with("~~~");
    if matches!(carry, Carry::Fence) {
        spans.push((0..line.len(), Kind::Str));
        if fence {
            *carry = Carry::Nothing;
        }
        return;
    }
    if fence {
        spans.push((0..line.len(), Kind::Str));
        *carry = Carry::Fence;
        return;
    }
    if text.starts_with('#') && text.trim_start_matches('#').starts_with(' ') {
        spans.push((start..line.len(), Kind::Keyword));
        return;
    }
    if text.starts_with('>') {
        spans.push((start..line.len(), Kind::Comment));
        return;
    }
    let mut at = start;
    while at < line.len() {
        let rest = &line[at..];
        let Some(ch) = rest.chars().next() else { break };
        match ch {
            '`' => {
                let end = text_end(line, at + 1, "`", false).unwrap_or(line.len());
                spans.push((at..end, Kind::Str));
                at = end;
            }
            // The address of a link: `[words](address)`.
            ']' if rest.starts_with("](") => {
                let end = rest.find(')').map_or(line.len(), |found| at + found);
                spans.push((at + 2..end, Kind::Function));
                at = end;
            }
            ch => at += ch.len_utf8(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds<'a>(name: &str, lines: &[&'a str]) -> Vec<Vec<(&'a str, Kind)>> {
        let spans = language(name).unwrap().highlight(lines);
        lines
            .iter()
            .zip(spans)
            .map(|(line, spans)| {
                spans
                    .into_iter()
                    .map(|(range, kind)| (&line[range], kind))
                    .collect()
            })
            .collect()
    }

    #[test]
    fn a_file_name_gives_its_language() {
        assert_eq!(language("main.RS").unwrap().name, "Rust");
        assert_eq!(language("Cargo.lock").unwrap().name, "TOML");
        assert_eq!(language("Dockerfile").unwrap().name, "Dockerfile");
        assert_eq!(language(".gitignore").unwrap().name, "Settings");
        assert!(language("notes.txt").is_none());
        assert!(language("README").is_none());
    }

    #[test]
    fn rust_tokens_get_their_kind() {
        use Kind::*;
        let found = kinds(
            "a.rs",
            &[
                "#[derive(Clone)]",
                "pub fn area<'a>(side: &'a f64) -> Option<f64> { // squared",
                "    println!(\"{} \\\" {}\", 'x', 0x1F_u8 != 2.5);",
                "    let text = r#\"one \" two\"#;",
            ],
        );
        assert_eq!(found[0], [("#[derive(Clone)]", Macro)]);
        assert_eq!(
            found[1],
            [
                ("pub", Keyword),
                ("fn", Keyword),
                ("f64", Type),
                ("Option", Type),
                ("f64", Type),
                ("// squared", Comment),
            ]
        );
        assert_eq!(
            found[2],
            [
                ("println!", Macro),
                ("\"{} \\\" {}\"", Str),
                ("'x'", Str),
                ("0x1F_u8", Number),
                ("2.5", Number),
            ]
        );
        assert_eq!(found[3], [("let", Keyword), ("r#\"one \" two\"#", Str)]);
    }

    #[test]
    fn what_a_line_leaves_open_carries_on() {
        use Kind::*;
        let found = kinds("a.c", &["int a; /* one", "two", "three */ return;"]);
        assert_eq!(found[0], [("int", Type), ("/* one", Comment)]);
        assert_eq!(found[1], [("two", Comment)]);
        assert_eq!(found[2], [("three */", Comment), ("return", Keyword)]);

        let found = kinds("a.py", &["x = \"\"\"one", "def two", "\"\"\" + len(x)"]);
        assert_eq!(found[0], [("\"\"\"one", Str)]);
        assert_eq!(found[1], [("def two", Str)]);
        assert_eq!(found[2], [("\"\"\"", Str), ("len", Function)]);

        // A string that may not span lines ends with its line.
        let found = kinds("a.js", &["let a = 'open", "let b = 1"]);
        assert_eq!(found[1], [("let", Keyword), ("1", Number)]);
    }

    #[test]
    fn keys_stand_apart_from_values() {
        use Kind::*;
        assert_eq!(
            kinds("a.json", &["{ \"name\": \"estiba\", \"ok\": true }"])[0],
            [
                ("\"name\"", Function),
                ("\"estiba\"", Str),
                ("\"ok\"", Function),
                ("true", Keyword),
            ]
        );
        assert_eq!(
            kinds(
                "a.toml",
                &[
                    "[package.metadata]",
                    "opt-level = 3 # fast",
                    "url = \"http://x#y\""
                ]
            ),
            [
                vec![("[package.metadata]", Type)],
                vec![("opt-level", Function), ("3", Number), ("# fast", Comment)],
                vec![("url", Function), ("\"http://x#y\"", Str)],
            ]
        );
        assert_eq!(
            kinds("a.yml", &["on: push", "  note: it's 12:30 # late"]),
            [
                vec![("on", Function)],
                vec![
                    ("note", Function),
                    ("12", Number),
                    ("30", Number),
                    ("# late", Comment)
                ],
            ]
        );
    }

    #[test]
    fn markup_and_markdown() {
        use Kind::*;
        assert_eq!(
            kinds(
                "a.html",
                &["<a href=\"x\"", "   class='b'>text</a><!-- note", "end -->"]
            ),
            [
                vec![("a", Keyword), ("href", Function), ("\"x\"", Str)],
                vec![
                    ("class", Function),
                    ("'b'", Str),
                    ("a", Keyword),
                    ("<!-- note", Comment)
                ],
                vec![("end -->", Comment)],
            ]
        );
        assert_eq!(
            kinds(
                "a.md",
                &[
                    "# Title",
                    "See `code` and [here](http://x).",
                    "```rust",
                    "fn x()",
                    "```",
                    "#hash"
                ]
            ),
            [
                vec![("# Title", Keyword)],
                vec![("`code`", Str), ("http://x", Function)],
                vec![("```rust", Str)],
                vec![("fn x()", Str)],
                vec![("```", Str)],
                vec![],
            ]
        );
    }

    #[test]
    fn spans_stay_in_order_on_any_text() {
        let lines = [
            "let ñandú = \"añil\" + 'é' /* ü",
            "ß */ $número @año #[x] <b ñ='ó'> `…` 1.5e3 r#\"ø",
            "\\",
            "'",
            "\"",
            "ø\"# end \"\"\" “quoted” — 3…",
        ];
        for language in LANGUAGES {
            for (line, spans) in lines.iter().zip(language.highlight(&lines)) {
                let mut last = 0;
                for (range, _) in spans {
                    assert!(
                        range.start >= last && range.end > range.start,
                        "{}",
                        language.name
                    );
                    assert!(line.is_char_boundary(range.start) && line.is_char_boundary(range.end));
                    last = range.end;
                }
                assert!(last <= line.len());
            }
        }
    }
}
