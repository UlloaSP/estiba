//! How a spreadsheet writes a number: the format codes of Excel, such as
//! `#,##0.00`, `0%`, `d-mmm-yy` or `[Red]-0.0;"none"`, read once and applied
//! to the numbers of the cells on show. Without GPUI.
//!
//! The code says what is written, and the regional format of Windows says
//! with which signs: the decimal point, what parts the thousands, what
//! parts a date, and the names of the months and the days. Excel does the
//! same, so a sheet reads here as it reads there on this machine.

use std::{cmp::Ordering, sync::OnceLock};

use windows::{
    Win32::Globalization::{
        GetLocaleInfoEx, LOCALE_S1159, LOCALE_S2359, LOCALE_SABBREVDAYNAME1,
        LOCALE_SABBREVMONTHNAME1, LOCALE_SCURRENCY, LOCALE_SDATE, LOCALE_SDAYNAME1,
        LOCALE_SDECIMAL, LOCALE_SLONGDATE, LOCALE_SMONTHNAME1, LOCALE_SSHORTDATE, LOCALE_STHOUSAND,
        LOCALE_STIME, LOCALE_STIMEFORMAT,
    },
    core::PCWSTR,
};

/// The most figures a number has for a sheet: what is past them is noise.
const FIGURES: usize = 15;
/// The most characters `General` gives a number.
pub const GENERAL_WIDTH: usize = 11;

/// The signs and the names a number and a date are written with.
#[derive(Clone, Debug, PartialEq)]
pub struct Locale {
    pub decimal: String,
    pub group: String,
    pub date: String,
    pub time: String,
    pub currency: String,
    pub months: [String; 12],
    pub short_months: [String; 12],
    /// From Sunday.
    pub days: [String; 7],
    pub short_days: [String; 7],
    pub am: String,
    pub pm: String,
    /// The short date, the long date and the time, as format codes.
    pub short_date: String,
    pub long_date: String,
    pub clock: String,
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

impl Locale {
    /// English as the United States writes it, which is also what a format
    /// code that names that language asks for.
    pub fn english() -> Locale {
        Locale {
            decimal: ".".into(),
            group: ",".into(),
            date: "/".into(),
            time: ":".into(),
            currency: "$".into(),
            months: MONTHS.map(String::from),
            short_months: MONTHS.map(|month| month[..3].to_string()),
            days: DAYS.map(String::from),
            short_days: DAYS.map(|day| day[..3].to_string()),
            am: "AM".into(),
            pm: "PM".into(),
            short_date: "m/d/yyyy".into(),
            long_date: "dddd, mmmm d, yyyy".into(),
            clock: "h:mm:ss AM/PM".into(),
        }
    }

    /// The regional format the user chose in Windows, asked once.
    pub fn here() -> &'static Locale {
        static HERE: OnceLock<Locale> = OnceLock::new();
        HERE.get_or_init(|| {
            let english = Locale::english();
            let said = |what: u32| {
                let mut text = [0u16; 128];
                let length = unsafe { GetLocaleInfoEx(PCWSTR::null(), what, Some(&mut text)) };
                (length > 1).then(|| String::from_utf16_lossy(&text[..length as usize - 1]))
            };
            let or = |what: u32, otherwise: &str| said(what).unwrap_or_else(|| otherwise.into());
            // Windows counts the days from Monday.
            let day = |first: u32, index: usize| said(first + ((index + 6) % 7) as u32);
            // A short name comes with a full stop in some languages, which
            // a sheet does not write.
            let short = |name: String| name.trim_end_matches('.').to_string();
            Locale {
                decimal: or(LOCALE_SDECIMAL, "."),
                group: or(LOCALE_STHOUSAND, ","),
                date: or(LOCALE_SDATE, "/"),
                time: or(LOCALE_STIME, ":"),
                currency: or(LOCALE_SCURRENCY, "$"),
                months: std::array::from_fn(|index| {
                    or(LOCALE_SMONTHNAME1 + index as u32, &english.months[index])
                }),
                short_months: std::array::from_fn(|index| {
                    short(or(
                        LOCALE_SABBREVMONTHNAME1 + index as u32,
                        &english.short_months[index],
                    ))
                }),
                days: std::array::from_fn(|index| {
                    day(LOCALE_SDAYNAME1, index).unwrap_or_else(|| english.days[index].clone())
                }),
                short_days: std::array::from_fn(|index| {
                    short(
                        day(LOCALE_SABBREVDAYNAME1, index)
                            .unwrap_or_else(|| english.short_days[index].clone()),
                    )
                }),
                am: or(LOCALE_S1159, "AM"),
                pm: or(LOCALE_S2359, "PM"),
                short_date: said(LOCALE_SSHORTDATE)
                    .map_or(english.short_date, |pattern| from_windows(&pattern)),
                long_date: said(LOCALE_SLONGDATE)
                    .map_or(english.long_date, |pattern| from_windows(&pattern)),
                clock: said(LOCALE_STIMEFORMAT)
                    .map_or(english.clock, |pattern| from_windows(&pattern)),
            }
        })
    }
}

/// A date or time pattern of Windows (`d/M/yyyy`, `H:mm:ss`, `h:mm tt`) as
/// a format code.
fn from_windows(pattern: &str) -> String {
    let mut code = String::new();
    let mut quoted = false;
    let mut letters = pattern.chars().peekable();
    while let Some(letter) = letters.next() {
        match letter {
            '\'' => {
                quoted = !quoted;
                code.push('"');
            }
            _ if quoted => code.push(letter),
            'M' => code.push('m'),
            'H' => code.push('h'),
            't' => {
                while letters.peek() == Some(&'t') {
                    letters.next();
                }
                code.push_str("AM/PM");
            }
            'g' => {}
            letter => code.push(letter),
        }
    }
    if quoted {
        code.push('"');
    }
    code
}

/// The code of a format the file names by number alone.
pub fn builtin(id: u32, locale: &Locale) -> Option<String> {
    let money = |code: &str| code.replace('$', &format!("\"{}\"", locale.currency));
    Some(match id {
        0 => "General".into(),
        1 => "0".into(),
        2 => "0.00".into(),
        3 => "#,##0".into(),
        4 => "#,##0.00".into(),
        5 => money("$#,##0_);($#,##0)"),
        6 => money("$#,##0_);[Red]($#,##0)"),
        7 => money("$#,##0.00_);($#,##0.00)"),
        8 => money("$#,##0.00_);[Red]($#,##0.00)"),
        9 => "0%".into(),
        10 => "0.00%".into(),
        11 => "0.00E+00".into(),
        12 => "# ?/?".into(),
        13 => "# ??/??".into(),
        // The short date of the system, as Excel shows this one. The
        // numbers the far east has for its dates are dates here too.
        14 | 27..=36 | 50..=58 => locale.short_date.clone(),
        15 => "d-mmm-yy".into(),
        16 => "d-mmm".into(),
        17 => "mmm-yy".into(),
        18 => "h:mm AM/PM".into(),
        19 => "h:mm:ss AM/PM".into(),
        20 => "h:mm".into(),
        21 => "h:mm:ss".into(),
        22 => format!("{} h:mm", locale.short_date),
        37 => "#,##0_);(#,##0)".into(),
        38 => "#,##0_);[Red](#,##0)".into(),
        39 => "#,##0.00_);(#,##0.00)".into(),
        40 => "#,##0.00_);[Red](#,##0.00)".into(),
        41 => "_(* #,##0_);_(* (#,##0);_(* \"-\"_);_(@_)".into(),
        42 => money("_($* #,##0_);_($* (#,##0);_($* \"-\"_);_(@_)"),
        43 => "_(* #,##0.00_);_(* (#,##0.00);_(* \"-\"??_);_(@_)".into(),
        44 => money("_($* #,##0.00_);_($* (#,##0.00);_($* \"-\"??_);_(@_)"),
        45 => "mm:ss".into(),
        46 => "[h]:mm:ss".into(),
        47 => "mm:ss.0".into(),
        48 => "##0.0E+0".into(),
        49 => "@".into(),
        _ => return None,
    })
}

/// One piece of a format.
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Text(String),
    /// A place for a figure: `0`, `#` or `?`.
    Digit(u8),
    Point,
    Percent,
    /// `E+` or `E-`: whether a rising power shows its sign.
    Power(bool),
    Slash,
    /// The text of the cell.
    At,
    /// What is repeated to fill the cell.
    Fill(char),
    General,
    /// The parts of a date, each with how many letters it was written with.
    Year(u8),
    Month(u8),
    Day(u8),
    Hour(u8),
    Minute(u8),
    Second(u8),
    /// The parts of a second, to so many places.
    Fraction(u8),
    /// The half of the day, and whether as one letter.
    HalfDay(bool),
    /// Hours, minutes or seconds counted past the day.
    Elapsed(u8, u8),
    DateSign,
    TimeSign,
    /// A full stop, before it is known what it is.
    Dot,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    General,
    Number,
    Date,
    Text,
}

/// What a pattern of the system stands in for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum System {
    LongDate,
    Clock,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    parts: Vec<Part>,
    kind: Kind,
    colour: Option<u32>,
    /// `[>100]`: the sign, and what the number is held against.
    condition: Option<(Ordering, bool, f64)>,
    groups: bool,
    /// How many times the number is taken by a thousand, and by a hundred.
    thousands: u32,
    percents: u32,
    english: bool,
    system: Option<System>,
}

impl Section {
    fn read(code: &str) -> Section {
        let mut section = Section {
            parts: Vec::new(),
            kind: Kind::Number,
            colour: None,
            condition: None,
            groups: false,
            thousands: 0,
            percents: 0,
            english: false,
            system: None,
        };
        let letters: Vec<char> = code.chars().collect();
        let mut at = 0;
        let mut text = String::new();
        macro_rules! part {
            ($part:expr) => {{
                if !text.is_empty() {
                    section.parts.push(Part::Text(std::mem::take(&mut text)));
                }
                section.parts.push($part);
            }};
        }
        let run = |at: usize| {
            let letter = letters[at].to_ascii_lowercase();
            letters[at..]
                .iter()
                .take_while(|other| other.to_ascii_lowercase() == letter)
                .count()
        };
        let follows = |at: usize, word: &str| {
            let word: Vec<char> = word.chars().collect();
            letters.len() >= at + word.len()
                && letters[at..at + word.len()]
                    .iter()
                    .zip(&word)
                    .all(|(letter, wanted)| letter.eq_ignore_ascii_case(wanted))
        };
        while at < letters.len() {
            let letter = letters[at];
            match letter {
                '"' => {
                    at += 1;
                    while at < letters.len() && letters[at] != '"' {
                        text.push(letters[at]);
                        at += 1;
                    }
                }
                '\\' => {
                    at += 1;
                    text.extend(letters.get(at));
                }
                // Room as wide as the letter that follows: a space is near
                // enough.
                '_' => {
                    at += 1;
                    text.push(' ');
                }
                '*' => {
                    at += 1;
                    if let Some(with) = letters.get(at) {
                        part!(Part::Fill(*with));
                    }
                }
                '[' => {
                    let end = letters[at..]
                        .iter()
                        .position(|letter| *letter == ']')
                        .map_or(letters.len(), |end| at + end);
                    let inside: String = letters[at + 1..end].iter().collect();
                    at = end;
                    let low = inside.to_ascii_lowercase();
                    if let Some(colour) = colour_named(&low) {
                        section.colour = Some(colour);
                    } else if let Some(rest) = inside.strip_prefix('$') {
                        let (sign, place) = rest.split_once('-').unwrap_or((rest, ""));
                        text.push_str(sign);
                        match u32::from_str_radix(place, 16).unwrap_or(0) & 0xffff {
                            0xf800 => section.system = Some(System::LongDate),
                            0xf400 => section.system = Some(System::Clock),
                            place => section.english = place & 0x3ff == 0x09,
                        }
                    } else if low.starts_with(['<', '>', '=']) {
                        let signs = low.chars().take_while(|sign| "<>=".contains(*sign)).count();
                        if let Ok(against) = low[signs..].trim().parse::<f64>() {
                            section.condition = match &low[..signs] {
                                "<" => Some((Ordering::Less, false, against)),
                                "<=" => Some((Ordering::Less, true, against)),
                                ">" => Some((Ordering::Greater, false, against)),
                                ">=" => Some((Ordering::Greater, true, against)),
                                "=" => Some((Ordering::Equal, true, against)),
                                "<>" => Some((Ordering::Equal, false, against)),
                                _ => None,
                            };
                        }
                    } else if !low.is_empty()
                        && ["h", "m", "s"]
                            .iter()
                            .any(|unit| low.chars().all(|letter| unit.starts_with(letter)))
                    {
                        part!(Part::Elapsed(low.as_bytes()[0], low.len().min(9) as u8));
                    }
                }
                '0' | '#' | '?' => part!(Part::Digit(letter as u8)),
                '.' => part!(Part::Dot),
                '%' => part!(Part::Percent),
                '@' => part!(Part::At),
                '/' => part!(Part::Slash),
                ':' => part!(Part::TimeSign),
                ',' => {
                    let after_digit = text.is_empty()
                        && matches!(section.parts.last(), Some(Part::Digit(_) | Part::Dot));
                    let commas = run(at);
                    let then = letters.get(at + commas);
                    if after_digit && matches!(then, Some('0' | '#' | '?')) {
                        section.groups = true;
                        at += commas - 1;
                    } else if after_digit {
                        section.thousands += commas as u32;
                        at += commas - 1;
                    } else {
                        text.push(',');
                    }
                }
                'E' | 'e' if matches!(letters.get(at + 1), Some('+' | '-')) => {
                    let plus = letters[at + 1] == '+';
                    at += 1;
                    part!(Part::Power(plus));
                }
                _ if follows(at, "general") => {
                    at += 6;
                    part!(Part::General);
                }
                _ if follows(at, "am/pm") => {
                    at += 4;
                    part!(Part::HalfDay(false));
                }
                _ if follows(at, "a/p") => {
                    at += 2;
                    part!(Part::HalfDay(true));
                }
                'y' | 'Y' | 'm' | 'M' | 'd' | 'D' | 'h' | 'H' | 's' | 'S' => {
                    let count = run(at);
                    at += count - 1;
                    let count = count.min(9) as u8;
                    part!(match letter.to_ascii_lowercase() {
                        'y' => Part::Year(count),
                        'm' => Part::Month(count),
                        'd' => Part::Day(count),
                        'h' => Part::Hour(count),
                        _ => Part::Second(count),
                    });
                }
                letter => text.push(letter),
            }
            at += 1;
        }
        if !text.is_empty() {
            section.parts.push(Part::Text(text));
        }
        section.settle();
        section
    }

    /// Works out what the section is for, and with it what its doubtful
    /// parts are: an `m` is a minute beside an hour or a second, a full stop
    /// is the decimal point of a number and the start of the parts of a
    /// second, a stroke parts a date and makes a fraction.
    fn settle(&mut self) {
        let dated = |part: &Part| {
            matches!(
                part,
                Part::Year(_)
                    | Part::Month(_)
                    | Part::Day(_)
                    | Part::Hour(_)
                    | Part::Minute(_)
                    | Part::Second(_)
                    | Part::HalfDay(_)
                    | Part::Elapsed(..)
            )
        };
        self.percents = self
            .parts
            .iter()
            .filter(|part| **part == Part::Percent)
            .count() as u32;
        self.kind = if self.parts.contains(&Part::General) {
            Kind::General
        } else if self.parts.iter().any(dated) {
            Kind::Date
        } else if self.parts.iter().any(|part| matches!(part, Part::Digit(_))) {
            Kind::Number
        } else if self.parts.contains(&Part::At) {
            Kind::Text
        } else {
            Kind::Number
        };
        match self.kind {
            Kind::Date => {
                // The part of a time that came last, to tell a minute by.
                let mut last = None;
                for index in 0..self.parts.len() {
                    match self.parts[index] {
                        Part::Month(count) => {
                            let next = self.parts[index + 1..].iter().find(|part| dated(part));
                            let before_second = matches!(next, Some(Part::Second(_)));
                            let after_hour = matches!(last, Some(b'h'));
                            if (after_hour || before_second) && count <= 2 {
                                self.parts[index] = Part::Minute(count);
                            }
                            last = Some(b'm');
                        }
                        Part::Hour(_) | Part::Elapsed(b'h', _) => last = Some(b'h'),
                        Part::Second(_) => last = Some(b's'),
                        Part::Year(_) | Part::Day(_) => last = Some(b'd'),
                        _ => {}
                    }
                }
                let mut parts = Vec::with_capacity(self.parts.len());
                let mut index = 0;
                while index < self.parts.len() {
                    let part = self.parts[index].clone();
                    index += 1;
                    match part {
                        Part::Dot => {
                            let zeros = self.parts[index..]
                                .iter()
                                .take_while(|part| **part == Part::Digit(b'0'))
                                .count();
                            if zeros > 0 {
                                parts.push(Part::Fraction(zeros.min(9) as u8));
                                index += zeros;
                            } else {
                                parts.push(Part::Text(".".into()));
                            }
                        }
                        Part::Slash => parts.push(Part::DateSign),
                        Part::Digit(sign) => parts.push(Part::Text((sign as char).to_string())),
                        Part::Percent => parts.push(Part::Text("%".into())),
                        part => parts.push(part),
                    }
                }
                self.parts = parts;
            }
            _ => {
                let mut pointed = false;
                let digits: Vec<usize> = (0..self.parts.len())
                    .filter(|index| matches!(self.parts[*index], Part::Digit(_)))
                    .collect();
                for index in 0..self.parts.len() {
                    match self.parts[index] {
                        Part::Dot if !pointed && self.kind == Kind::Number => {
                            pointed = true;
                            self.parts[index] = Part::Point;
                        }
                        Part::Dot => self.parts[index] = Part::Text(".".into()),
                        Part::TimeSign => self.parts[index] = Part::Text(":".into()),
                        // A fraction has a figure on either side.
                        Part::Slash => {
                            let fraction = self.kind == Kind::Number
                                && digits.first().is_some_and(|first| *first < index)
                                && (digits.last().is_some_and(|last| *last > index)
                                    || matches!(self.parts.get(index + 1), Some(Part::Text(text)) if text.starts_with(|letter: char| letter.is_ascii_digit())));
                            if !fraction {
                                self.parts[index] = Part::Text("/".into());
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    fn admits(&self, number: f64) -> bool {
        match self.condition {
            None => true,
            Some((Ordering::Less, or_equal, against)) => {
                number < against || (or_equal && number == against)
            }
            Some((Ordering::Greater, or_equal, against)) => {
                number > against || (or_equal && number == against)
            }
            Some((Ordering::Equal, equal, against)) => (number == against) == equal,
        }
    }

    /// Whether the section writes a sign before its figures.
    fn signs_itself(&self) -> bool {
        self.parts
            .iter()
            .take_while(|part| !matches!(part, Part::Digit(_) | Part::General))
            .any(|part| matches!(part, Part::Text(text) if text.contains(['-', '('])))
    }

    /// Whether only numbers below zero come here, so that the section
    /// writes their sign itself.
    fn below_zero(&self) -> bool {
        matches!(self.condition, Some((Ordering::Less, or_equal, against))
            if against < 0. || (against == 0. && !or_equal))
    }
}

/// The colour a format code names, as `0xRRGGBBAA`.
fn colour_named(name: &str) -> Option<u32> {
    Some(match name {
        "black" => 0x0000_00ff,
        "white" => 0xffff_ffff,
        "red" => 0xff00_00ff,
        "green" => 0x00ff_00ff,
        "blue" => 0x0000_ffff,
        "yellow" => 0xffff_00ff,
        "magenta" => 0xff00_ffff,
        "cyan" => 0x00ff_ffff,
        _ => {
            let number: usize = name.strip_prefix("color")?.trim().parse().ok()?;
            let rgb = *crate::sheet::INDEXED.get(number.checked_add(7)?)?;
            rgb << 8 | 0xff
        }
    })
}

/// What a cell shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub text: String,
    /// Where in the text the room that is left over goes: what is before
    /// stands at the left of the cell and what is after at its right.
    pub fill: Option<usize>,
    /// The colour the format gives the text, over the one of the font.
    pub colour: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Format {
    sections: Vec<Section>,
}

impl Default for Format {
    fn default() -> Self {
        Format::read("General")
    }
}

impl Format {
    pub fn read(code: &str) -> Format {
        let mut sections = Vec::new();
        let mut start = 0;
        let mut closing = None;
        let mut skip = false;
        for (at, letter) in code.char_indices() {
            if std::mem::take(&mut skip) {
                continue;
            }
            match (closing, letter) {
                (Some(end), letter) if letter == end => closing = None,
                (Some(_), _) => {}
                (None, '"') => closing = Some('"'),
                (None, '[') => closing = Some(']'),
                (None, '\\' | '_' | '*') => skip = true,
                (None, ';') => {
                    sections.push(Section::read(&code[start..at]));
                    start = at + 1;
                }
                _ => {}
            }
        }
        sections.push(Section::read(&code[start..]));
        sections.truncate(4);
        Format { sections }
    }

    /// Whether numbers are written the way that makes them fit their cell.
    pub fn is_general(&self) -> bool {
        self.sections.len() == 1
            && self.sections[0].kind == Kind::General
            && self.sections[0].parts.len() == 1
    }

    /// Whether what is typed in such a cell is kept as text.
    pub fn is_text(&self) -> bool {
        self.sections.len() == 1 && self.sections[0].kind == Kind::Text
    }

    /// Whether a number of this format is a date or a time.
    pub fn is_date(&self) -> bool {
        self.sections
            .first()
            .is_some_and(|section| section.kind == Kind::Date)
    }

    /// The section a number is written by, and whether its sign is still
    /// to be written.
    fn section_for(&self, number: f64) -> Option<(&Section, bool)> {
        let numeric = match self.sections.len() {
            4 => &self.sections[..3],
            _ => &self.sections[..],
        };
        let conditions = numeric.iter().any(|section| section.condition.is_some());
        if conditions {
            let found = numeric.iter().find(|section| section.admits(number))?;
            let signed = number < 0. && !found.below_zero() && !found.signs_itself();
            return Some((found, signed));
        }
        Some(match numeric {
            [only] => (only, number < 0.),
            [positive, negative] => {
                if number < 0. {
                    (negative, false)
                } else {
                    (positive, false)
                }
            }
            [positive, negative, zero, ..] => {
                if number > 0. {
                    (positive, false)
                } else if number < 0. {
                    (negative, false)
                } else {
                    (zero, false)
                }
            }
            [] => return None,
        })
    }

    /// A number as the format writes it. `from_1904` is the day a workbook
    /// counts its dates from.
    pub fn number(&self, number: f64, from_1904: bool, locale: &Locale) -> Shown {
        let general = || Shown {
            text: general(number, GENERAL_WIDTH, locale).unwrap_or_else(|| number.to_string()),
            ..Shown::default()
        };
        if !number.is_finite() {
            return general();
        }
        let Some((section, signed)) = self.section_for(number) else {
            return general();
        };
        let mut shown = Shown {
            colour: section.colour,
            ..Shown::default()
        };
        let english;
        let locale = if section.english {
            english = Locale {
                decimal: locale.decimal.clone(),
                group: locale.group.clone(),
                ..Locale::english()
            };
            &english
        } else {
            locale
        };
        match section.kind {
            Kind::Text => {
                let said = general().text;
                for part in &section.parts {
                    match part {
                        Part::Text(text) => shown.text.push_str(text),
                        Part::At => shown.text.push_str(&said),
                        Part::Fill(_) => shown.fill = shown.fill.or(Some(shown.text.len())),
                        _ => {}
                    }
                }
            }
            Kind::General => {
                let said = general_of(number.abs(), GENERAL_WIDTH, locale)
                    .unwrap_or_else(|| number.abs().to_string());
                if signed || (number < 0. && self.sections.len() == 1) {
                    shown.text.push('-');
                }
                for part in &section.parts {
                    match part {
                        Part::Text(text) => shown.text.push_str(text),
                        Part::General => shown.text.push_str(&said),
                        Part::Fill(_) => shown.fill = shown.fill.or(Some(shown.text.len())),
                        _ => {}
                    }
                }
            }
            Kind::Date => {
                let system = section.system.map(|system| {
                    Section::read(match system {
                        System::LongDate => &locale.long_date,
                        System::Clock => &locale.clock,
                    })
                });
                let section = system.as_ref().unwrap_or(section);
                match moment(number, from_1904, section) {
                    Some(moment) => write_date(&moment, section, locale, &mut shown),
                    // A day before the first one has no date.
                    None => return general(),
                }
            }
            Kind::Number => {
                if signed {
                    shown.text.push('-');
                }
                write_number(number.abs(), section, locale, &mut shown);
            }
        }
        shown
    }

    /// A text as the format writes it: as it is, unless the format has a
    /// section for texts.
    pub fn text(&self, text: &str) -> Shown {
        let section = match self.sections.as_slice() {
            [.., fourth] if self.sections.len() == 4 => Some(fourth),
            [only] if only.kind == Kind::Text => Some(only),
            _ => None,
        };
        let Some(section) = section.filter(|section| section.parts.contains(&Part::At)) else {
            return Shown {
                text: text.to_string(),
                ..Shown::default()
            };
        };
        let mut shown = Shown {
            colour: section.colour,
            ..Shown::default()
        };
        for part in &section.parts {
            match part {
                Part::Text(literal) => shown.text.push_str(literal),
                Part::At => shown.text.push_str(text),
                Part::Fill(_) => shown.fill = shown.fill.or(Some(shown.text.len())),
                _ => {}
            }
        }
        shown
    }
}

/// The figures of a number that is not below zero: `0.d₁d₂d₃… × 10^point`.
#[derive(Clone, Debug, Default, PartialEq)]
struct Figures {
    digits: Vec<u8>,
    point: i32,
}

impl Figures {
    fn of(number: f64) -> Figures {
        if number == 0. || !number.is_finite() {
            return Figures::default();
        }
        let written = format!("{:.*e}", FIGURES - 1, number.abs());
        let (mantissa, power) = written.split_once('e').unwrap_or((&written, "0"));
        let mut digits: Vec<u8> = mantissa
            .bytes()
            .filter(u8::is_ascii_digit)
            .map(|digit| digit - b'0')
            .collect();
        while digits.last() == Some(&0) {
            digits.pop();
        }
        Figures {
            digits,
            point: power.parse::<i32>().unwrap_or(0) + 1,
        }
    }

    /// Rounded to so many places after the point, a half going up.
    fn rounded(mut self, places: i32) -> Figures {
        let keep = self.point + places;
        if keep < 0 {
            return Figures::default();
        }
        let keep = keep as usize;
        if keep >= self.digits.len() {
            return self;
        }
        let up = self.digits[keep] >= 5;
        self.digits.truncate(keep);
        if up {
            let mut at = keep;
            loop {
                if at == 0 {
                    self.digits.insert(0, 1);
                    self.point += 1;
                    break;
                }
                at -= 1;
                if self.digits[at] == 9 {
                    self.digits[at] = 0;
                } else {
                    self.digits[at] += 1;
                    break;
                }
            }
        }
        while self.digits.last() == Some(&0) {
            self.digits.pop();
        }
        if self.digits.is_empty() {
            self.point = 0;
        }
        self
    }

    /// The figures before the point, none for a number below one.
    fn whole(&self) -> String {
        (0..self.point.max(0) as usize)
            .map(|at| (b'0' + self.digits.get(at).copied().unwrap_or(0)) as char)
            .collect()
    }

    /// The first `places` figures after the point.
    fn part(&self, places: usize) -> String {
        (0..places as i32)
            .map(|at| {
                let index = self.point + at;
                let digit = if index < 0 {
                    0
                } else {
                    self.digits.get(index as usize).copied().unwrap_or(0)
                };
                (b'0' + digit) as char
            })
            .collect()
    }

    /// How many places after the point it takes to write all of it.
    fn places(&self) -> usize {
        (self.digits.len() as i32 - self.point).max(0) as usize
    }

    fn is_zero(&self) -> bool {
        self.digits.is_empty()
    }
}

/// A number the way `General` writes it, in `most` characters at most. A
/// number with more figures than fit is rounded, and one too large or too
/// small for that is written with a power of ten. `None` when not even that
/// fits.
pub fn general(number: f64, most: usize, locale: &Locale) -> Option<String> {
    if number < 0. {
        let most = most.checked_sub(1)?;
        return general_of(-number, most, locale).map(|text| format!("-{text}"));
    }
    general_of(number, most, locale)
}

fn general_of(number: f64, most: usize, locale: &Locale) -> Option<String> {
    let figures = Figures::of(number);
    if figures.is_zero() {
        return (most >= 1).then(|| "0".to_string());
    }
    let most = most.min(GENERAL_WIDTH);
    let plain = |figures: &Figures, places: usize| {
        let whole = figures.whole();
        let mut text = if whole.is_empty() {
            "0".to_string()
        } else {
            whole
        };
        if places > 0 {
            text.push_str(&locale.decimal);
            text.push_str(&figures.part(places));
        }
        text
    };
    let whole = figures.point.max(1) as usize;
    // All of it, when all of it fits.
    let places = figures.places();
    if figures.point <= GENERAL_WIDTH as i32 && whole + places + usize::from(places > 0) <= most {
        return Some(plain(&figures, places));
    }
    // Rounded, unless that would leave little of a small number.
    if figures.point <= GENERAL_WIDTH as i32 && figures.point > -4 && whole <= most {
        let room = most.saturating_sub(whole + 1);
        let rounded = figures.clone().rounded(room as i32);
        if rounded.point.max(1) as usize <= most && !rounded.is_zero() {
            let places = rounded.places().min(room);
            return Some(plain(&rounded, places));
        }
    }
    // With a power of ten: 1.23457E+11.
    for places in (0..=5usize).rev() {
        let mut mantissa = Figures {
            digits: figures.digits.clone(),
            point: 1,
        }
        .rounded(places as i32);
        let mut power = figures.point - 1;
        if mantissa.point > 1 {
            mantissa.point = 1;
            power += 1;
        }
        let shown = mantissa.places().min(places);
        let text = format!(
            "{}E{}{:02}",
            plain(&mantissa, shown),
            if power < 0 { '-' } else { '+' },
            power.abs()
        );
        if text.chars().count() <= most {
            return Some(text);
        }
    }
    None
}

/// Puts the figures before the point into their places, from the last to
/// the first, with what stands between them. What the places do not hold
/// goes before the first.
fn write_whole(parts: &[Part], figures: &str, groups: bool, locale: &Locale) -> String {
    let figures = figures.as_bytes();
    let places = parts
        .iter()
        .filter(|part| matches!(part, Part::Digit(_)))
        .count();
    // Each piece is written back to front.
    let mut pieces: Vec<String> = Vec::new();
    let mut placed = 0;
    let mut written = 0;
    let figure = |written: &mut usize, pieces: &mut Vec<String>, sign: char| {
        if groups && *written > 0 && written.is_multiple_of(3) {
            pieces.push(locale.group.clone());
        }
        pieces.push(sign.to_string());
        *written += 1;
    };
    for part in parts.iter().rev() {
        match part {
            Part::Digit(kind) => {
                placed += 1;
                if written < figures.len() {
                    let sign = figures[figures.len() - 1 - written] as char;
                    figure(&mut written, &mut pieces, sign);
                    if placed == places {
                        while written < figures.len() {
                            let sign = figures[figures.len() - 1 - written] as char;
                            figure(&mut written, &mut pieces, sign);
                        }
                    }
                } else {
                    match kind {
                        b'0' => figure(&mut written, &mut pieces, '0'),
                        b'?' => pieces.push(" ".into()),
                        _ => {}
                    }
                }
            }
            Part::Text(text) => pieces.push(text.clone()),
            Part::Percent => pieces.push("%".into()),
            _ => {}
        }
    }
    pieces.into_iter().rev().collect()
}

/// Puts the figures after the point into their places.
fn write_part(parts: &[Part], figures: &str, text: &mut String) {
    let figures = figures.as_bytes();
    let mut at = 0;
    for part in parts {
        match part {
            Part::Digit(kind) => {
                let figure = figures.get(at).copied().unwrap_or(b'0');
                let more = figures
                    .get(at..)
                    .is_some_and(|rest| rest.iter().any(|figure| *figure != b'0'));
                at += 1;
                match kind {
                    b'0' => text.push(figure as char),
                    _ if more => text.push(figure as char),
                    b'?' => text.push(' '),
                    _ => {}
                }
            }
            Part::Text(literal) => text.push_str(literal),
            Part::Percent => text.push('%'),
            _ => {}
        }
    }
}

fn write_number(number: f64, section: &Section, locale: &Locale, shown: &mut Shown) {
    let number =
        number * 100f64.powi(section.percents as i32) / 1000f64.powi(section.thousands as i32);
    // What is before the first place and after the last is written around
    // the number, and what fills the cell is told apart.
    let mut parts: Vec<Part> = Vec::new();
    for part in &section.parts {
        match part {
            Part::Fill(_)
                if shown.fill.is_none()
                    && !parts.iter().any(|part| matches!(part, Part::Digit(_))) =>
            {
                let before = write_whole(&parts, "", false, locale);
                shown.text.push_str(&before);
                shown.fill = Some(shown.text.len());
                parts.clear();
            }
            Part::Fill(_) => {}
            Part::At => {}
            part => parts.push(part.clone()),
        }
    }
    let count = |parts: &[Part]| {
        parts
            .iter()
            .filter(|part| matches!(part, Part::Digit(_)))
            .count()
    };
    if let Some(power) = parts.iter().position(|part| matches!(part, Part::Power(_))) {
        let (mantissa, raised) = parts.split_at(power);
        let plus = raised[0] == Part::Power(true);
        let raised = &raised[1..];
        let point = mantissa.iter().position(|part| *part == Part::Point);
        let (whole, part) = match point {
            Some(point) => (&mantissa[..point], &mantissa[point + 1..]),
            None => (mantissa, &[][..]),
        };
        let step = count(whole).max(1) as i32;
        let figures = Figures::of(number);
        let mut power = if figures.is_zero() {
            0
        } else {
            (figures.point - 1).div_euclid(step) * step
        };
        let mut scaled = Figures {
            digits: figures.digits.clone(),
            point: figures.point - power,
        }
        .rounded(count(part) as i32);
        if scaled.point > step {
            power += step;
            scaled.point -= step;
        }
        shown
            .text
            .push_str(&write_whole(whole, &scaled.whole(), false, locale));
        if point.is_some() {
            shown.text.push_str(&locale.decimal);
            write_part(part, &scaled.part(count(part)), &mut shown.text);
        }
        shown.text.push('E');
        if power < 0 {
            shown.text.push('-');
        } else if plus {
            shown.text.push('+');
        }
        shown.text.push_str(&write_whole(
            raised,
            &power.abs().to_string(),
            false,
            locale,
        ));
        return;
    }
    if let Some(stroke) = parts.iter().position(|part| *part == Part::Slash) {
        write_fraction(number, &parts, stroke, locale, shown);
        return;
    }
    let point = parts.iter().position(|part| *part == Part::Point);
    let (whole, part) = match point {
        Some(point) => (&parts[..point], &parts[point + 1..]),
        None => (&parts[..], &[][..]),
    };
    let places = count(part);
    let figures = Figures::of(number).rounded(places as i32);
    shown.text.push_str(&write_whole(
        whole,
        &figures.whole(),
        section.groups,
        locale,
    ));
    if point.is_some() {
        shown.text.push_str(&locale.decimal);
        write_part(part, &figures.part(places), &mut shown.text);
    }
}

/// A number as a whole and a fraction: `# ?/?`, `# ??/??`, `# ?/8`.
fn write_fraction(number: f64, parts: &[Part], stroke: usize, locale: &Locale, shown: &mut Shown) {
    let (before, after) = (&parts[..stroke], &parts[stroke + 1..]);
    // The places of what is above the stroke are the last run of them
    // before it, and what comes before that run is the whole.
    let above_from = before
        .iter()
        .rposition(|part| !matches!(part, Part::Digit(_)))
        .map_or(0, |at| at + 1);
    let whole_parts = &before[..above_from];
    let above_parts = &before[above_from..];
    let has_whole = whole_parts
        .iter()
        .any(|part| matches!(part, Part::Digit(_)));
    let below_places = after
        .iter()
        .take_while(|part| matches!(part, Part::Digit(_)))
        .count();
    let fixed: Option<u64> = match after.first() {
        Some(Part::Text(text)) if below_places == 0 => {
            let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
            digits.parse().ok().filter(|below| *below > 0)
        }
        _ => None,
    };
    let mut whole = if has_whole { number.floor() } else { 0. };
    let rest = number - whole;
    let (mut above, below) = match fixed {
        Some(below) => ((rest * below as f64).round() as u64, below),
        None => {
            let most = 10u64.pow(below_places.clamp(1, 4) as u32) - 1;
            let mut best = (0u64, 1u64, f64::MAX);
            for below in 1..=most {
                let above = (rest * below as f64).round();
                let off = (rest - above / below as f64).abs();
                if off < best.2 - 1e-12 {
                    best = (above as u64, below, off);
                }
            }
            (best.0, best.1)
        }
    };
    if has_whole && above >= below {
        whole += 1.;
        above = 0;
    }
    let figures = Figures::of(whole);
    if above == 0 && has_whole {
        // A whole number leaves the room of its fraction empty.
        shown
            .text
            .push_str(&write_whole(whole_parts, &figures.whole(), false, locale).replace('#', ""));
        if figures.is_zero() && !shown.text.ends_with('0') {
            shown.text = shown.text.trim_end().to_string();
            shown.text.push('0');
        }
        let width = above_parts.len()
            + 1
            + below_places.max(fixed.map_or(0, |below| below.to_string().len()));
        shown.text.push_str(&" ".repeat(width));
        return;
    }
    if has_whole {
        let written = write_whole(whole_parts, &figures.whole(), false, locale);
        shown.text.push_str(&written);
    }
    shown
        .text
        .push_str(&write_whole(above_parts, &above.to_string(), false, locale));
    shown.text.push('/');
    let below = below.to_string();
    shown.text.push_str(&below);
    if fixed.is_none() {
        shown
            .text
            .push_str(&" ".repeat(below_places.saturating_sub(below.len())));
    }
    for part in after
        .iter()
        .skip(below_places.max(usize::from(fixed.is_some())))
    {
        if let Part::Text(text) = part {
            shown.text.push_str(text);
        }
    }
}

/// A day and a time of it.
#[derive(Debug, PartialEq)]
struct Moment {
    year: i64,
    month: u32,
    day: u32,
    /// From Sunday.
    weekday: usize,
    /// The seconds of the day, and the parts of the last one.
    seconds: u32,
    fraction: f64,
    /// All the seconds since the day the count starts.
    elapsed: f64,
}

/// The day a count of days from the first of March of the year nought
/// falls on.
fn civil(days: i64) -> (i64, u32, u32) {
    let era = days.div_euclid(146_097);
    let day = days.rem_euclid(146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let of_year = day - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let day = (of_year - (153 * month + 2) / 5 + 1) as u32;
    let month = if month < 10 { month + 3 } else { month - 9 } as u32;
    (year + era * 400 + i64::from(month <= 2), month, day)
}

/// The moment a number stands for: days since the end of 1899, or since the
/// start of 1904 in a workbook that says so. The seconds are rounded to
/// what the section shows of them.
fn moment(serial: f64, from_1904: bool, section: &Section) -> Option<Moment> {
    let serial = if from_1904 { serial + 1462. } else { serial };
    if !(0. ..2_958_466.).contains(&serial) {
        return None;
    }
    let places = section
        .parts
        .iter()
        .find_map(|part| match part {
            Part::Fraction(places) => Some(*places),
            _ => None,
        })
        .unwrap_or(0);
    let by = 10f64.powi(i32::from(places));
    let total = ((serial * 86_400.) * by).round() / by;
    let days = (total / 86_400.).floor();
    let of_day = total - days * 86_400.;
    let seconds = of_day.floor() as u32;
    let days = days as i64;
    // The sheet has a 29th of February in 1900, which the year did not.
    let (year, month, day) = match days {
        0 => (1900, 1, 0),
        60 => (1900, 2, 29),
        days if days < 60 => civil(days + 693_900),
        days => civil(days + 693_899),
    };
    Some(Moment {
        year,
        month,
        day,
        weekday: ((days + 6) % 7) as usize,
        seconds,
        fraction: of_day - f64::from(seconds),
        elapsed: total,
    })
}

fn write_date(moment: &Moment, section: &Section, locale: &Locale, shown: &mut Shown) {
    use std::fmt::Write as _;
    let halves = section
        .parts
        .iter()
        .any(|part| matches!(part, Part::HalfDay(_)));
    let hour = moment.seconds / 3600;
    let text = &mut shown.text;
    for part in &section.parts {
        let _ = match part {
            Part::Text(literal) => write!(text, "{literal}"),
            Part::DateSign => write!(text, "{}", locale.date),
            Part::TimeSign => write!(text, "{}", locale.time),
            Part::Year(1 | 2) => write!(text, "{:02}", moment.year % 100),
            Part::Year(_) => write!(text, "{}", moment.year),
            Part::Month(1) => write!(text, "{}", moment.month),
            Part::Month(2) => write!(text, "{:02}", moment.month),
            Part::Month(3) => write!(text, "{}", locale.short_months[moment.month as usize - 1]),
            Part::Month(5) => {
                let first = locale.months[moment.month as usize - 1].chars().next();
                write!(text, "{}", first.unwrap_or(' '))
            }
            Part::Month(_) => write!(text, "{}", locale.months[moment.month as usize - 1]),
            Part::Day(1) => write!(text, "{}", moment.day),
            Part::Day(2) => write!(text, "{:02}", moment.day),
            Part::Day(3) => write!(text, "{}", locale.short_days[moment.weekday]),
            Part::Day(_) => write!(text, "{}", locale.days[moment.weekday]),
            Part::Hour(count) => {
                let hour = match (halves, hour % 12) {
                    (false, _) => hour,
                    (true, 0) => 12,
                    (true, hour) => hour,
                };
                if *count >= 2 {
                    write!(text, "{hour:02}")
                } else {
                    write!(text, "{hour}")
                }
            }
            Part::Minute(1) => write!(text, "{}", moment.seconds % 3600 / 60),
            Part::Minute(_) => write!(text, "{:02}", moment.seconds % 3600 / 60),
            Part::Second(1) => write!(text, "{}", moment.seconds % 60),
            Part::Second(_) => write!(text, "{:02}", moment.seconds % 60),
            Part::Fraction(places) => {
                let places = usize::from(*places);
                let parts = (moment.fraction * 10f64.powi(places as i32)).round() as u64;
                write!(text, "{}{parts:0places$}", locale.decimal)
            }
            Part::HalfDay(short) => {
                let half = match (hour < 12, short) {
                    (true, true) => "A",
                    (false, true) => "P",
                    (true, false) => locale.am.as_str(),
                    (false, false) => locale.pm.as_str(),
                };
                // A language with no name for the halves of the day shows
                // the ones a sheet is written with.
                match (half.is_empty(), hour < 12) {
                    (false, _) => write!(text, "{half}"),
                    (true, true) => write!(text, "AM"),
                    (true, false) => write!(text, "PM"),
                }
            }
            Part::Elapsed(unit, count) => {
                let whole = match unit {
                    b'h' => moment.elapsed / 3600.,
                    b'm' => moment.elapsed / 60.,
                    _ => moment.elapsed,
                }
                .floor() as u64;
                let count = usize::from(*count);
                write!(text, "{whole:0count$}")
            }
            Part::Fill(_) => {
                shown.fill = shown.fill.or(Some(text.len()));
                Ok(())
            }
            _ => Ok(()),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shows(code: &str, number: f64) -> String {
        Format::read(code)
            .number(number, false, &Locale::english())
            .text
    }

    fn spanish() -> Locale {
        Locale {
            decimal: ",".into(),
            group: ".".into(),
            currency: "\u{20ac}".into(),
            short_date: "dd/mm/yyyy".into(),
            long_date: "dddd, d\" de \"mmmm\" de \"yyyy".into(),
            clock: "h:mm:ss".into(),
            months: std::array::from_fn(|index| {
                [
                    "enero",
                    "febrero",
                    "marzo",
                    "abril",
                    "mayo",
                    "junio",
                    "julio",
                    "agosto",
                    "septiembre",
                    "octubre",
                    "noviembre",
                    "diciembre",
                ][index]
                    .to_string()
            }),
            short_months: std::array::from_fn(|index| {
                [
                    "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sep", "oct", "nov",
                    "dic",
                ][index]
                    .to_string()
            }),
            days: std::array::from_fn(|index| {
                [
                    "domingo",
                    "lunes",
                    "martes",
                    "mi\u{e9}rcoles",
                    "jueves",
                    "viernes",
                    "s\u{e1}bado",
                ][index]
                    .to_string()
            }),
            ..Locale::english()
        }
    }

    #[test]
    fn general_writes_a_number_in_eleven_characters_at_most() {
        let general = |number: f64| general(number, GENERAL_WIDTH, &Locale::english()).unwrap();
        assert_eq!(general(0.), "0");
        assert_eq!(general(42.), "42");
        assert_eq!(general(-3.5), "-3.5");
        assert_eq!(general(0.1 + 0.2), "0.3");
        assert_eq!(general(1234567.891234), "1234567.891");
        assert_eq!(general(12345678901.), "12345678901");
        assert_eq!(general(123456789012.), "1.23457E+11");
        assert_eq!(general(0.123456789012), "0.123456789");
        assert_eq!(general(0.00001234), "0.00001234");
        assert_eq!(general(0.000012345678912), "1.23457E-05");
        assert_eq!(general(0.0001234567891234), "0.000123457");
        assert_eq!(general(1e20), "1E+20");
        assert_eq!(general(99999999999.9), "1E+11");
        assert_eq!(general(1.0 / 3.0), "0.333333333");
    }

    #[test]
    fn general_narrows_a_number_to_the_room_it_has() {
        let within = |number: f64, most: usize| general(number, most, &Locale::english());
        assert_eq!(within(1234.5678, 6).as_deref(), Some("1234.6"));
        assert_eq!(within(1234.5678, 4).as_deref(), Some("1235"));
        assert_eq!(within(123456789., 5).as_deref(), Some("1E+08"));
        assert_eq!(within(123456789., 7).as_deref(), Some("1.2E+08"));
        assert_eq!(within(123456789., 3), None);
        assert_eq!(within(-0.5, 2).as_deref(), Some("-1"));
        assert_eq!(
            general(1234.5, GENERAL_WIDTH, &spanish()).as_deref(),
            Some("1234,5")
        );
    }

    #[test]
    fn figures_fill_their_places() {
        assert_eq!(shows("0", 3.6), "4");
        assert_eq!(shows("0.00", 3.14659), "3.15");
        assert_eq!(shows("0.00", -0.005), "-0.01");
        assert_eq!(shows("0.00", 2.675), "2.68");
        assert_eq!(shows("0.0", 0.25), "0.3");
        assert_eq!(shows("#,##0", 1234567.), "1,234,567");
        assert_eq!(shows("#,##0.00", 1234.5), "1,234.50");
        assert_eq!(shows("#,##0", 0.4), "0");
        assert_eq!(shows("#.##", 0.5), ".5");
        assert_eq!(shows("#.##", 5.), "5.");
        assert_eq!(shows("000", 7.), "007");
        assert_eq!(shows("00000", 123456.), "123456");
        assert_eq!(shows("0.0??", 1.5), "1.5  ");
        assert_eq!(shows("#,##0,", 1234567.), "1,235");
        assert_eq!(shows("0.0,,\"M\"", 12_345_678.), "12.3M");
        assert_eq!(shows("(###) ###-####", 5551234567.), "(555) 123-4567");
        assert_eq!(shows("00-00-00", 123456.), "12-34-56");
    }

    #[test]
    fn the_signs_are_those_of_the_place() {
        let spanish = spanish();
        let shows =
            |code: &str, number: f64| Format::read(code).number(number, false, &spanish).text;
        assert_eq!(shows("#,##0.00", 1234567.891), "1.234.567,89");
        assert_eq!(shows("0.0%", 0.256), "25,6%");
        assert_eq!(shows("General", 0.5), "0,5");
        assert_eq!(
            Format::read(&builtin(7, &spanish).unwrap())
                .number(-12.5, false, &spanish)
                .text,
            "(\u{20ac}12,50)"
        );
        assert_eq!(shows(&builtin(14, &spanish).unwrap(), 45000.), "15/03/2023");
    }

    #[test]
    fn percentages_powers_and_fractions_are_written() {
        assert_eq!(shows("0%", 0.256), "26%");
        assert_eq!(shows("0.00%", 0.12345), "12.35%");
        assert_eq!(shows("0.00E+00", 123456.), "1.23E+05");
        assert_eq!(shows("0.00E+00", 0.000123), "1.23E-04");
        assert_eq!(shows("0.00E+00", 0.), "0.00E+00");
        assert_eq!(shows("0.0E-0", 12345.), "1.2E4");
        assert_eq!(shows("##0.0E+0", 12345.), "12.3E+3");
        assert_eq!(shows("0.00E+00", 9.999e9), "1.00E+10");
        assert_eq!(shows("# ?/?", 2.5), "2 1/2");
        assert_eq!(shows("# ??/??", 3.142857), "3  1/7 ");
        assert_eq!(shows("# ?/8", 0.375), " 3/8");
        assert_eq!(shows("# ?/?", 3.), "3    ");
        assert_eq!(shows("?/?", 2.5), "5/2");
    }

    #[test]
    fn a_format_has_a_section_for_each_kind_of_number() {
        let code = "#,##0.00;[Red]-#,##0.00;\"nil\";\"text: \"@";
        assert_eq!(shows(code, 5.), "5.00");
        assert_eq!(shows(code, -5.), "-5.00");
        assert_eq!(shows(code, 0.), "nil");
        let format = Format::read(code);
        let locale = Locale::english();
        assert_eq!(format.number(-5., false, &locale).colour, Some(0xff00_00ff));
        assert_eq!(format.number(5., false, &locale).colour, None);
        assert_eq!(format.text("yes").text, "text: yes");
        assert_eq!(shows("0;(0)", -7.), "(7)");
        assert_eq!(shows("[>=100]\"high\";[<10]\"low\";0", 150.), "high");
        assert_eq!(shows("[>=100]\"high\";[<10]\"low\";0", 5.), "low");
        assert_eq!(shows("[>=100]\"high\";[<10]\"low\";0", 50.), "50");
        assert_eq!(shows("[Blue][>0]0;[<0]-0", -3.), "-3");
        assert_eq!(
            Format::read("[Color 3]0").number(1., false, &locale).colour,
            Some(0xff00_00ff)
        );
        assert_eq!(Format::read("0").text("as it is").text, "as it is");
        assert!(Format::read("@").is_text() && Format::read("General").is_general());
        assert_eq!(shows("@", 12.5), "12.5");
        assert_eq!(shows("\"about \"General", -2.5), "-about 2.5");
    }

    #[test]
    fn money_stands_at_one_end_and_its_sign_at_the_other() {
        let format = Format::read("_($* #,##0.00_);_($* (#,##0.00);_($* \"-\"??_);_(@_)");
        let locale = Locale::english();
        let shown = format.number(1234.5, false, &locale);
        assert_eq!((shown.text.as_str(), shown.fill), (" $1,234.50 ", Some(2)));
        let shown = format.number(-1234.5, false, &locale);
        assert_eq!((shown.text.as_str(), shown.fill), (" $(1,234.50)", Some(2)));
        let shown = format.number(0., false, &locale);
        assert_eq!((shown.text.as_str(), shown.fill), (" $-   ", Some(2)));
        assert_eq!(format.text("due").text, " due ");
        assert_eq!(shows("[$\u{20ac}-407] #,##0.00", 9.5), "\u{20ac} 9.50");
        assert_eq!(shows("#,##0.00\\ \"kr\"", 9.5), "9.50 kr");
    }

    #[test]
    fn a_number_is_a_day_and_a_time() {
        // The 15th of March of 2023, a Wednesday, at a quarter to seven in
        // the evening.
        let serial = 45000.78125;
        assert_eq!(shows("yyyy-mm-dd", serial), "2023-03-15");
        assert_eq!(shows("m/d/yy", serial), "3/15/23");
        assert_eq!(shows("d-mmm-yy", serial), "15-Mar-23");
        assert_eq!(
            shows("dddd, mmmm d, yyyy", serial),
            "Wednesday, March 15, 2023"
        );
        assert_eq!(shows("ddd mmmmm", serial), "Wed M");
        assert_eq!(shows("h:mm", serial), "18:45");
        assert_eq!(shows("hh:mm:ss", serial), "18:45:00");
        assert_eq!(shows("h:mm AM/PM", serial), "6:45 PM");
        assert_eq!(shows("h:mm a/p", 0.25), "6:00 A");
        assert_eq!(shows("yyyy-mm-dd hh:mm", serial), "2023-03-15 18:45");
        assert_eq!(shows("mm:ss.00", 0.0001234), "00:10.66");
        assert_eq!(shows("[h]:mm:ss", 1.5), "36:00:00");
        assert_eq!(shows("[mm]:ss", 0.0625), "90:00");
        assert_eq!(shows("d.m.yyyy", serial), "15.3.2023");
        assert_eq!(shows("mmm", 1.), "Jan");
        // The day the sheet has and the year did not, and the ones around.
        assert_eq!(shows("yyyy-mm-dd", 59.), "1900-02-28");
        assert_eq!(shows("yyyy-mm-dd", 60.), "1900-02-29");
        assert_eq!(shows("yyyy-mm-dd", 61.), "1900-03-01");
        assert_eq!(shows("yyyy-mm-dd", 1.), "1900-01-01");
        assert_eq!(shows("yyyy-mm-dd", -1.), "-1");
        // A second short of midnight is the next day.
        assert_eq!(
            shows("yyyy-mm-dd hh:mm:ss", 45000.999999),
            "2023-03-16 00:00:00"
        );
        let format = Format::read("yyyy-mm-dd");
        assert_eq!(
            format.number(43538., true, &Locale::english()).text,
            "2023-03-15"
        );
        assert!(format.is_date() && !Format::read("0.00").is_date());
    }

    #[test]
    fn the_names_of_a_date_are_those_of_the_place_unless_the_code_says() {
        let spanish = spanish();
        let shows = |code: &str| Format::read(code).number(45000., false, &spanish).text;
        assert_eq!(shows("d \"de\" mmmm"), "15 de marzo");
        assert_eq!(
            shows("ddd d-mmm"),
            "mi\u{e9} 15-mar"
                .replace("mi\u{e9}", "Wed")
                .replace("Wed", &spanish.short_days[3])
        );
        assert_eq!(shows("[$-409]mmmm d"), "March 15");
        assert_eq!(
            shows("[$-F800]dddd, mmmm dd, yyyy"),
            "mi\u{e9}rcoles, 15 de marzo de 2023"
        );
        assert_eq!(from_windows("d/M/yyyy"), "d/m/yyyy");
        assert_eq!(
            from_windows("dddd, d' de 'MMMM' de 'yyyy"),
            "dddd, d\" de \"mmmm\" de \"yyyy"
        );
        assert_eq!(from_windows("H:mm:ss"), "h:mm:ss");
        assert_eq!(from_windows("h:mm:ss tt"), "h:mm:ss AM/PM");
    }

    #[test]
    fn a_number_keeps_fifteen_figures_and_rounds_a_half_up() {
        assert_eq!(Figures::of(0.1 + 0.2), Figures::of(0.3));
        let figures = Figures::of(1234.5);
        assert_eq!((figures.whole().as_str(), figures.places()), ("1234", 1));
        assert_eq!(Figures::of(0.125).rounded(2).part(2), "13");
        assert_eq!(Figures::of(999.96).rounded(1).whole(), "1000");
        assert_eq!(Figures::of(0.004).rounded(2), Figures::default());
        assert_eq!(Figures::of(0.05).rounded(1).part(1), "1");
    }
}
