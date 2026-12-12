//! A font file as a specimen: the alphabet and a sentence in a few sizes,
//! drawn from the outlines in the file, and what the font says about itself.
//! Without GPUI. The font is never installed or handed to Windows.
//!
//! The specimen is an SVG drawing of the outlines. Letters stand side by side
//! by their own width alone: pairs are not kerned.

use std::{fmt::Write as _, path::Path};

use ttf_parser::{Face, GlyphId, OutlineBuilder, name_id};

use crate::lang::{en, t};
use crate::theme::{self, TEXT};

pub const UNREADABLE: &str = en!("This font could not be read.");
pub const UNDRAWABLE: &str = en!("Estiba cannot draw this font.");

/// A font file larger than this is not read. The largest that come with
/// Windows are well under it.
const MOST_BYTES: u64 = 256 << 20;
const PAD: f32 = 16.;
const ALPHABET: [&str; 3] = [
    "ABCDEFGHIJKLMNOPQRSTUVWXYZ",
    "abcdefghijklmnopqrstuvwxyz",
    "0123456789 .,:;!?&@#%()",
];
const SENTENCE: &str = en!("The quick brown fox jumps over the lazy dog");
const SENTENCE_SIZES: [f32; 5] = [32., 24., 18., 14., 12.];
/// How many of its own signs a font without the alphabet shows.
const SIGNS: usize = 120;

pub struct Font {
    pub facts: Vec<(&'static str, String)>,
    /// An SVG drawing as wide and as high as the room given.
    pub specimen: String,
}

/// Whether the file is a font read here, going by its name.
pub fn reads(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, extension)| {
        matches!(
            extension.to_ascii_lowercase().as_str(),
            "ttf" | "otf" | "ttc" | "otc"
        )
    })
}

/// The first font of a file, with a specimen for a room of this size.
pub fn read(path: &Path, width: f32, height: f32) -> Result<Font, &'static str> {
    let size = std::fs::metadata(path).map_err(|_| UNREADABLE)?.len();
    if size > MOST_BYTES {
        return Err(UNDRAWABLE);
    }
    let data = std::fs::read(path).map_err(|_| UNREADABLE)?;
    from_bytes(&data, width, height)
}

fn from_bytes(data: &[u8], width: f32, height: f32) -> Result<Font, &'static str> {
    let face = Face::parse(data, 0).map_err(|_| UNDRAWABLE)?;
    if face.units_per_em() == 0 {
        return Err(UNDRAWABLE);
    }
    Ok(Font {
        facts: facts(&face, data),
        specimen: specimen(&face, width, height),
    })
}

fn facts(face: &Face, data: &[u8]) -> Vec<(&'static str, String)> {
    let name = |ids: [u16; 2]| {
        ids.into_iter().find_map(|id| {
            face.names()
                .into_iter()
                .filter(|name| name.name_id == id)
                .find_map(|name| name.to_string())
                .map(|name| name.trim().to_string())
                .filter(|name| !name.is_empty())
        })
    };
    let mut facts = Vec::new();
    if let Some(family) = name([name_id::TYPOGRAPHIC_FAMILY, name_id::FAMILY]) {
        facts.push((t("Family"), family));
    }
    if let Some(style) = name([name_id::TYPOGRAPHIC_SUBFAMILY, name_id::SUBFAMILY]) {
        facts.push((t("Style"), style));
    }
    if let Some(version) = name([name_id::VERSION, name_id::VERSION]) {
        // What made the file often follows the number.
        let version = version.strip_prefix("Version ").unwrap_or(&version);
        let version = version.split(';').next().unwrap_or(version).trim();
        facts.push((t("Version"), version.to_string()));
    }
    facts.push((
        t("Glyphs"),
        crate::files::format_count(u64::from(face.number_of_glyphs())),
    ));
    let axes: Vec<String> = face
        .variation_axes()
        .into_iter()
        .map(|axis| match &axis.tag.to_bytes() {
            b"wght" => t("weight").to_string(),
            b"wdth" => t("width").to_string(),
            b"ital" => t("italic").to_string(),
            b"slnt" => t("slant").to_string(),
            b"opsz" => t("optical size").to_string(),
            _ => axis.tag.to_string(),
        })
        .collect();
    if !axes.is_empty() {
        facts.push((t("Varies in"), axes.join(t(", "))));
    }
    if let Some(fonts) = ttf_parser::fonts_in_collection(data).filter(|&fonts| fonts > 1) {
        facts.push((t("Fonts in the file"), fonts.to_string()));
    }
    facts
}

/// The outlines of the letters drawn so far, as the path of an SVG.
struct Page<'a> {
    face: &'a Face<'a>,
    path: String,
    width: f32,
    height: f32,
    /// The top of the next line.
    top: f32,
}

struct Pen<'a> {
    path: &'a mut String,
    left: f32,
    baseline: f32,
    scale: f32,
}

impl Pen<'_> {
    fn point(&self, x: f32, y: f32) -> (f32, f32) {
        (self.left + x * self.scale, self.baseline - y * self.scale)
    }
}

impl OutlineBuilder for Pen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.point(x, y);
        let _ = write!(self.path, "M{x:.1} {y:.1}");
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.point(x, y);
        let _ = write!(self.path, "L{x:.1} {y:.1}");
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (x1, y1) = self.point(x1, y1);
        let (x, y) = self.point(x, y);
        let _ = write!(self.path, "Q{x1:.1} {y1:.1} {x:.1} {y:.1}");
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (x1, y1) = self.point(x1, y1);
        let (x2, y2) = self.point(x2, y2);
        let (x, y) = self.point(x, y);
        let _ = write!(self.path, "C{x1:.1} {y1:.1} {x2:.1} {y2:.1} {x:.1} {y:.1}");
    }

    fn close(&mut self) {
        self.path.push('Z');
    }
}

impl Page<'_> {
    /// Writes a text at a size, on as many lines as it takes. Words stay
    /// whole where they fit a line. Says whether all of it found room.
    fn write(&mut self, text: &str, size: f32) -> bool {
        let scale = size / f32::from(self.face.units_per_em());
        let (ascent, descent) = (
            f32::from(self.face.ascender()) * scale,
            -f32::from(self.face.descender()) * scale,
        );
        let line = (ascent + descent + f32::from(self.face.line_gap()) * scale)
            .clamp(size * 1.1, size * 1.7);
        let glyph = |letter: char| self.face.glyph_index(letter);
        let advance = |glyph: Option<GlyphId>| {
            glyph
                .and_then(|glyph| self.face.glyph_hor_advance(glyph))
                .map_or(size * 0.3, |advance| f32::from(advance) * scale)
        };
        let room = (self.width - 2. * PAD).max(size);
        let mut lines: Vec<Vec<(Option<GlyphId>, f32)>> = vec![Vec::new()];
        let mut left = 0.;
        for word in text.split_inclusive(' ') {
            let wide: f32 = word
                .trim_end()
                .chars()
                .map(|letter| advance(glyph(letter)))
                .sum();
            if left > 0. && left + wide > room {
                lines.push(Vec::new());
                left = 0.;
            }
            for letter in word.chars() {
                let glyph = glyph(letter);
                let step = advance(glyph);
                // A word wider than the line breaks where the line ends.
                if left > 0. && left + step > room && letter != ' ' {
                    lines.push(Vec::new());
                    left = 0.;
                }
                if let Some(line) = lines.last_mut() {
                    line.push((glyph, left));
                }
                left += step;
            }
        }
        for letters in lines {
            if self.top + line > self.height - PAD {
                return false;
            }
            // The ascent of some fonts is far above their letters. The line
            // is as high as said, with the letters on a baseline inside it.
            let baseline = self.top + ascent.min(line - descent.min(line * 0.3));
            for (glyph, left) in letters {
                let Some(glyph) = glyph else {
                    continue;
                };
                let mut pen = Pen {
                    path: &mut self.path,
                    left: PAD + left,
                    baseline,
                    scale,
                };
                self.face.outline_glyph(glyph, &mut pen);
            }
            self.top += line;
        }
        true
    }
}

fn specimen(face: &Face, width: f32, height: f32) -> String {
    let mut page = Page {
        face,
        path: String::new(),
        width,
        height,
        top: PAD,
    };
    let has_alphabet = ['A', 'a', 'e', 'Z'].into_iter().all(|letter| {
        face.glyph_index(letter)
            .is_some_and(|glyph| face.glyph_bounding_box(glyph).is_some())
    });
    if has_alphabet {
        let fits = ALPHABET.into_iter().all(|line| page.write(line, 22.));
        page.top += 12.;
        if fits {
            for size in SENTENCE_SIZES {
                if !page.write(t(SENTENCE), size) {
                    break;
                }
                page.top += 8.;
            }
        }
    } else {
        // A font of symbols, or of another script: the signs it has.
        page.write(&signs(face), 28.);
    }
    // The colour of the text in the theme in force. A change of theme has
    // the specimen drawn again.
    let ink = theme::shade(TEXT);
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width:.0}\" height=\"{height:.0}\" \
         viewBox=\"0 0 {width:.0} {height:.0}\"><path fill=\"#{ink:06X}\" d=\"{}\"/></svg>",
        page.path
    )
}

/// The first signs a font has, with a space between them.
fn signs(face: &Face) -> String {
    let mut found = Vec::new();
    let tables = face.tables().cmap.into_iter();
    for table in tables.flat_map(|cmap| cmap.subtables) {
        if !table.is_unicode() || !found.is_empty() {
            continue;
        }
        table.codepoints(|code| {
            if found.len() < SIGNS
                && let Some(sign) = char::from_u32(code)
                && !sign.is_control()
                && !sign.is_whitespace()
            {
                found.push(sign);
            }
        });
    }
    let mut text = String::new();
    for sign in found {
        text.push(sign);
        text.push(' ');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: &[u8] = include_bytes!("../assets/fonts/AtkinsonHyperlegibleNext-Regular.ttf");

    #[test]
    fn a_font_says_what_it_is() {
        let font = from_bytes(OWN, 520., 600.).unwrap();
        let fact = |label: &str| {
            font.facts
                .iter()
                .find(|(name, _)| *name == label)
                .map(|(_, value)| value.as_str())
        };
        assert_eq!(fact("Family"), Some("Atkinson Hyperlegible Next"));
        assert_eq!(fact("Style"), Some("Regular"));
        assert!(fact("Glyphs").is_some());
        assert!(fact("Fonts in the file").is_none());
        assert!(reads("Inter.TTF") && reads("a.otf") && !reads("a.woff2") && !reads("ttf"));
    }

    #[test]
    fn the_specimen_fits_its_room() {
        let wide = from_bytes(OWN, 520., 600.).unwrap().specimen;
        assert!(wide.starts_with("<svg") && wide.contains("width=\"520\""));
        assert!(wide.contains("d=\"M"));
        // A narrow room takes more lines and still stays inside.
        let narrow = from_bytes(OWN, 200., 600.).unwrap().specimen;
        let lowest = |drawing: &str| {
            drawing
                .split(['M', 'L'])
                .skip(1)
                .filter_map(|point| {
                    point
                        .split([' ', 'L', 'Q', 'C', 'Z', '"'])
                        .nth(1)?
                        .parse()
                        .ok()
                })
                .fold(0f32, f32::max)
        };
        assert!(lowest(&narrow) <= 600. && lowest(&wide) <= 600.);
        let rightmost = |drawing: &str| {
            drawing
                .split('M')
                .skip(1)
                .filter_map(|point| point.split(' ').next()?.parse().ok())
                .fold(0f32, f32::max)
        };
        assert!(rightmost(&narrow) <= 200.);
        // No room at all draws nothing and does not fail.
        assert!(
            from_bytes(OWN, 520., 20.)
                .unwrap()
                .specimen
                .contains("d=\"\"")
        );
        assert_eq!(
            from_bytes(b"not a font", 520., 600.).err(),
            Some(UNDRAWABLE)
        );
    }
}
