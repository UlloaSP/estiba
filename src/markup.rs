//! The tags and the text of an XML or an HTML file, one after another.
//! Nothing is asked of the file: a tag that is never closed, a stray `<` and
//! an entity nobody knows all come through as the nearest thing they can be.
//! Without GPUI.

use std::borrow::Cow;

#[derive(Debug, PartialEq)]
pub enum Token<'a> {
    Open {
        name: &'a str,
        /// What stands after the name, for `attribute` to look through.
        attributes: &'a str,
        /// It ends in `/>`: no closing tag follows.
        closed: bool,
    },
    Close(&'a str),
    /// Text with its entities still in it.
    Text(&'a str),
    /// Text that is to be taken as it is written.
    Raw(&'a str),
}

pub struct Tokens<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Tokens<'a> {
    pub fn new(text: &'a str) -> Self {
        Tokens { text, at: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    /// Goes past the next `end`, or to the end of the file, and gives what
    /// was before it.
    fn past(&mut self, end: &str) -> &'a str {
        let rest = self.rest();
        match rest.find(end) {
            Some(found) => {
                self.at += found + end.len();
                &rest[..found]
            }
            None => {
                self.at = self.text.len();
                rest
            }
        }
    }

    /// Everything up to the tag that closes `name`, taken as it is written,
    /// and goes past that tag. For a script, a style and the like, whose
    /// insides are not markup.
    pub fn until_close(&mut self, name: &str) -> &'a str {
        let rest = self.rest();
        let mut from = 0;
        while let Some(found) = rest[from..].find("</") {
            let start = from + found;
            let after = &rest[start + 2..];
            let named = after
                .get(..name.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(name));
            if named
                && after[name.len()..]
                    .chars()
                    .next()
                    .is_none_or(|next| next == '>' || next == '/' || next.is_whitespace())
            {
                self.at += start;
                self.past(">");
                return &rest[..start];
            }
            from = start + 2;
        }
        self.at = self.text.len();
        rest
    }

    /// Goes past everything inside the element that was just opened, other
    /// elements of the same name included, and past its closing tag.
    pub fn skip_past(&mut self, name: &str) {
        let mut depth = 1;
        for token in self.by_ref() {
            match token {
                Token::Open {
                    name: inner,
                    closed: false,
                    ..
                } if inner == name => depth += 1,
                Token::Close(inner) if inner == name => {
                    depth -= 1;
                    if depth == 0 {
                        return;
                    }
                }
                _ => {}
            }
        }
    }
}

impl<'a> Iterator for Tokens<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        loop {
            let rest = self.rest();
            if rest.is_empty() {
                return None;
            }
            if !rest.starts_with('<') {
                let end = rest.find('<').unwrap_or(rest.len());
                self.at += end;
                return Some(Token::Text(&rest[..end]));
            }
            if rest.starts_with("<!--") {
                self.at += 4;
                self.past("-->");
            } else if rest.starts_with("<![CDATA[") {
                self.at += 9;
                return Some(Token::Raw(self.past("]]>")));
            } else if rest.starts_with("<!") || rest.starts_with("<?") {
                self.past(">");
            } else if let Some(after) = rest.strip_prefix("</") {
                let end = after.find('>').unwrap_or(after.len());
                self.at += 2 + (end + 1).min(after.len());
                let name = after[..end].split_whitespace().next().unwrap_or("");
                return Some(Token::Close(name));
            } else if rest[1..].starts_with(|first: char| first.is_alphabetic() || first == '_') {
                let after = &rest[1..];
                let name_end = after
                    .find(|letter: char| letter.is_whitespace() || letter == '>' || letter == '/')
                    .unwrap_or(after.len());
                // The end of the tag is the first `>` outside a quoted value.
                let mut quote = None;
                let mut end = after.len();
                for (place, letter) in after[name_end..].char_indices() {
                    match (quote, letter) {
                        (None, '"' | '\'') => quote = Some(letter),
                        (Some(open), letter) if open == letter => quote = None,
                        (None, '>') => {
                            end = name_end + place;
                            break;
                        }
                        _ => {}
                    }
                }
                self.at += 1 + (end + 1).min(after.len());
                let inside = &after[name_end..end];
                let closed = inside.ends_with('/');
                return Some(Token::Open {
                    name: &after[..name_end],
                    attributes: inside.strip_suffix('/').unwrap_or(inside),
                    closed,
                });
            } else {
                // A `<` that opens nothing is a letter like any other.
                let end = rest[1..].find('<').map_or(rest.len(), |found| found + 1);
                self.at += end;
                return Some(Token::Text(&rest[..end]));
            }
        }
    }
}

/// The value of an attribute, with its entities read. The name is matched
/// whatever its case.
pub fn attribute<'a>(attributes: &'a str, wanted: &str) -> Option<Cow<'a, str>> {
    let mut rest = attributes;
    loop {
        rest = rest.trim_start_matches(|letter: char| letter.is_whitespace() || letter == '/');
        if rest.is_empty() {
            return None;
        }
        let name_end = rest
            .find(|letter: char| letter.is_whitespace() || letter == '=')
            .unwrap_or(rest.len());
        let name = &rest[..name_end];
        rest = rest[name_end..].trim_start();
        let mut value = "";
        if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            match after.chars().next() {
                Some(quote @ ('"' | '\'')) => {
                    let inside = &after[1..];
                    let end = inside.find(quote).unwrap_or(inside.len());
                    value = &inside[..end];
                    rest = &inside[(end + 1).min(inside.len())..];
                }
                _ => {
                    let end = after.find(char::is_whitespace).unwrap_or(after.len());
                    value = &after[..end];
                    rest = &after[end..];
                }
            }
        }
        if name.eq_ignore_ascii_case(wanted) {
            return Some(decoded(value));
        }
        if name.is_empty() {
            // Something that is no name: step over it.
            let mut letters = rest.chars();
            letters.next();
            rest = letters.as_str();
        }
    }
}

/// The names of the letters and signs from U+00A0 to U+00FF, in their order.
const LATIN: [&str; 96] = [
    "nbsp", "iexcl", "cent", "pound", "curren", "yen", "brvbar", "sect", "uml", "copy", "ordf",
    "laquo", "not", "shy", "reg", "macr", "deg", "plusmn", "sup2", "sup3", "acute", "micro",
    "para", "middot", "cedil", "sup1", "ordm", "raquo", "frac14", "frac12", "frac34", "iquest",
    "Agrave", "Aacute", "Acirc", "Atilde", "Auml", "Aring", "AElig", "Ccedil", "Egrave", "Eacute",
    "Ecirc", "Euml", "Igrave", "Iacute", "Icirc", "Iuml", "ETH", "Ntilde", "Ograve", "Oacute",
    "Ocirc", "Otilde", "Ouml", "times", "Oslash", "Ugrave", "Uacute", "Ucirc", "Uuml", "Yacute",
    "THORN", "szlig", "agrave", "aacute", "acirc", "atilde", "auml", "aring", "aelig", "ccedil",
    "egrave", "eacute", "ecirc", "euml", "igrave", "iacute", "icirc", "iuml", "eth", "ntilde",
    "ograve", "oacute", "ocirc", "otilde", "ouml", "divide", "oslash", "ugrave", "uacute", "ucirc",
    "uuml", "yacute", "thorn", "yuml",
];

const OTHERS: [(&str, char); 44] = [
    ("amp", '&'),
    ("lt", '<'),
    ("gt", '>'),
    ("quot", '"'),
    ("apos", '\''),
    ("ndash", '\u{2013}'),
    ("mdash", '\u{2014}'),
    ("lsquo", '\u{2018}'),
    ("rsquo", '\u{2019}'),
    ("sbquo", '\u{201a}'),
    ("ldquo", '\u{201c}'),
    ("rdquo", '\u{201d}'),
    ("bdquo", '\u{201e}'),
    ("dagger", '\u{2020}'),
    ("bull", '\u{2022}'),
    ("hellip", '\u{2026}'),
    ("permil", '\u{2030}'),
    ("prime", '\u{2032}'),
    ("lsaquo", '\u{2039}'),
    ("rsaquo", '\u{203a}'),
    ("euro", '\u{20ac}'),
    ("trade", '\u{2122}'),
    ("larr", '\u{2190}'),
    ("uarr", '\u{2191}'),
    ("rarr", '\u{2192}'),
    ("darr", '\u{2193}'),
    ("harr", '\u{2194}'),
    ("rArr", '\u{21d2}'),
    ("minus", '\u{2212}'),
    ("infin", '\u{221e}'),
    ("asymp", '\u{2248}'),
    ("ne", '\u{2260}'),
    ("le", '\u{2264}'),
    ("ge", '\u{2265}'),
    ("ensp", ' '),
    ("emsp", ' '),
    ("thinsp", ' '),
    ("zwnj", '\u{200c}'),
    ("zwj", '\u{200d}'),
    ("OElig", '\u{152}'),
    ("oelig", '\u{153}'),
    ("Scaron", '\u{160}'),
    ("scaron", '\u{161}'),
    ("check", '\u{2713}'),
];

fn named(name: &str) -> Option<char> {
    if let Some(place) = LATIN.iter().position(|known| *known == name) {
        return char::from_u32(0xa0 + place as u32);
    }
    OTHERS
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, letter)| *letter)
}

/// A text with its entities read: `&amp;`, `&#233;`, `&#xe9;`. One nobody
/// knows stays as it is written.
pub fn decoded(text: &str) -> Cow<'_, str> {
    if !text.contains('&') {
        return Cow::Borrowed(text);
    }
    let mut read = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        read.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let end = after
            .char_indices()
            .take(12)
            .find(|(_, letter)| !(letter.is_ascii_alphanumeric() || *letter == '#'))
            .map_or(after.len().min(12), |(place, _)| place);
        let name = &after[..end];
        let letter = match name.strip_prefix('#') {
            Some(number) => match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok(),
                None => number.parse().ok(),
            }
            .and_then(|code| match code {
                // What Windows-1252 has where Latin-1 has controls: pages
                // written on Windows count on it.
                0x80..=0x9f => Some(windows_1252(code as u8)),
                code => char::from_u32(code),
            }),
            None => named(name),
        };
        match letter {
            Some(letter) => {
                read.push(letter);
                rest = &after[end..];
                rest = rest.strip_prefix(';').unwrap_or(rest);
            }
            None => {
                read.push('&');
                rest = after;
            }
        }
    }
    read.push_str(rest);
    Cow::Owned(read)
}

/// What a byte is in Windows-1252, which is Latin-1 but for 0x80 to 0x9F.
pub fn windows_1252(byte: u8) -> char {
    const HIGH: [char; 32] = [
        '\u{20ac}', '\u{81}', '\u{201a}', '\u{192}', '\u{201e}', '\u{2026}', '\u{2020}',
        '\u{2021}', '\u{2c6}', '\u{2030}', '\u{160}', '\u{2039}', '\u{152}', '\u{8d}', '\u{17d}',
        '\u{8f}', '\u{90}', '\u{2018}', '\u{2019}', '\u{201c}', '\u{201d}', '\u{2022}', '\u{2013}',
        '\u{2014}', '\u{2dc}', '\u{2122}', '\u{161}', '\u{203a}', '\u{153}', '\u{9d}', '\u{17e}',
        '\u{178}',
    ];
    match byte {
        0x80..=0x9f => HIGH[usize::from(byte - 0x80)],
        byte => char::from(byte),
    }
}

/// The bytes of a file as text: UTF-8, UTF-16 when it starts with its mark,
/// and Windows-1252 when it is neither.
pub fn text_of(bytes: &[u8]) -> String {
    let wide = |big: bool| {
        let (pairs, _) = bytes[2..].as_chunks::<2>();
        let units: Vec<u16> = pairs
            .iter()
            .map(|pair| {
                if big {
                    u16::from_be_bytes(*pair)
                } else {
                    u16::from_le_bytes(*pair)
                }
            })
            .collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xff, 0xfe, ..] => wide(false),
        [0xfe, 0xff, ..] => wide(true),
        _ => match std::str::from_utf8(bytes) {
            Ok(text) => text.trim_start_matches('\u{feff}').to_string(),
            // A file cut in the middle of its last letter is still UTF-8.
            Err(error) if error.error_len().is_none() && error.valid_up_to() > 64 => {
                String::from_utf8_lossy(bytes).into_owned()
            }
            Err(_) => bytes.iter().map(|byte| windows_1252(*byte)).collect(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_text_and_what_is_neither_come_one_by_one() {
        let read: Vec<_> = Tokens::new(
            "<?xml version=\"1.0\"?><!DOCTYPE a><a x='1 > 0'>one<!-- <b> --><b/>2 < 3</a ><![CDATA[<raw>]]>",
        )
        .collect();
        assert_eq!(
            read,
            vec![
                Token::Open {
                    name: "a",
                    attributes: " x='1 > 0'",
                    closed: false
                },
                Token::Text("one"),
                Token::Open {
                    name: "b",
                    attributes: "",
                    closed: true
                },
                Token::Text("2 "),
                Token::Text("< 3"),
                Token::Close("a"),
                Token::Raw("<raw>"),
            ]
        );
    }

    #[test]
    fn a_file_cut_short_ends_where_it_ends() {
        let read: Vec<_> = Tokens::new("<p class=\"x").collect();
        assert_eq!(read.len(), 1);
        assert!(Tokens::new("text <!-- never closed").count() == 1);
        assert!(Tokens::new("</").count() == 1);
    }

    #[test]
    fn what_is_inside_a_script_is_not_markup() {
        let mut tokens = Tokens::new("<script>if (a</b) { '</scripted>' }</SCRIPT >after");
        tokens.next();
        assert_eq!(tokens.until_close("script"), "if (a</b) { '</scripted>' }");
        assert_eq!(tokens.next(), Some(Token::Text("after")));
        let mut tokens = Tokens::new("<a><a>in</a>still</a>out");
        tokens.next();
        tokens.skip_past("a");
        assert_eq!(tokens.next(), Some(Token::Text("out")));
    }

    #[test]
    fn attributes_are_found_whatever_their_quotes() {
        let attributes = " w:val=\"Heading1\" HREF='a&amp;b' hidden width=40 data-x = \"y\"";
        assert_eq!(attribute(attributes, "w:val").as_deref(), Some("Heading1"));
        assert_eq!(attribute(attributes, "href").as_deref(), Some("a&b"));
        assert_eq!(attribute(attributes, "hidden").as_deref(), Some(""));
        assert_eq!(attribute(attributes, "width").as_deref(), Some("40"));
        assert_eq!(attribute(attributes, "data-x").as_deref(), Some("y"));
        assert_eq!(attribute(attributes, "val"), None);
        assert_eq!(attribute(" = = \"", "x"), None);
    }

    #[test]
    fn entities_are_read_and_unknown_ones_left() {
        assert_eq!(
            decoded(
                "a &lt; b &amp;&amp; caf&eacute; &#233;&#xE9; &#150; &nbsp;&copy; &bogus; & &#;"
            ),
            "a < b && caf\u{e9} \u{e9}\u{e9} \u{2013} \u{a0}\u{a9} &bogus; & &#;"
        );
        assert_eq!(decoded("&amp"), "&");
    }

    #[test]
    fn bytes_become_text_whatever_they_are_written_in() {
        assert_eq!(text_of("\u{feff}caf\u{e9}".as_bytes()), "caf\u{e9}");
        assert_eq!(
            text_of(&[b'c', b'a', b'f', 0xe9, 0x93]),
            "caf\u{e9}\u{201c}"
        );
        let mut cut = "a".repeat(100).into_bytes();
        cut.push(0xc3);
        assert!(text_of(&cut).ends_with("a\u{fffd}"));
        assert_eq!(text_of(&[0xff, 0xfe, b'h', 0, b'i', 0]), "hi");
    }
}
