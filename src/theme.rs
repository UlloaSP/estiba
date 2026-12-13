//! Colour and size tokens. `design/DESIGN.md` is the source of truth.
//!
//! The colour constants are the dark theme, and they are the names the views
//! use in every theme: `c` gives the colour a name has in the theme in force.
//!
//! The sizes written here and in the views are the ones of text at 100 %.
//! What holds text goes through `scaled`, or through one of the functions
//! below it, and grows with the text size the user chose.

use std::sync::atomic::{AtomicU8, Ordering};

use gpui::{Hsla, Pixels, Rgba, px, rgb, rgba};

use crate::lang::{en, t};

pub const UI_FONT: &str = "Atkinson Hyperlegible Next";
pub const MONO_FONT: &str = "Atkinson Hyperlegible Mono";

pub const CHROME: u32 = 0x151A19;
pub const HOLD: u32 = 0x1A201F;
pub const DECK: u32 = 0x222927;
pub const HOVER: u32 = 0x262E2C;
pub const RAISED: u32 = 0x2B3331;
pub const RAISED_HOVER: u32 = 0x34403D;
pub const LINE: u32 = 0x313A38;
pub const LINE_2: u32 = 0x44504D;
pub const METER_TRACK: u32 = 0x2E3735;
pub const METER_TRACK_ON_BONE: u32 = 0xC3CCC8;
/// The part of a waveform that has not played yet.
pub const WAVE_REST: u32 = 0x414C49;
pub const TEXT: u32 = 0xDDE3E0;
pub const TEXT_2: u32 = 0x9AA6A2;
pub const TEXT_3: u32 = 0x6B7774;
pub const BONE: u32 = 0xE3E8E5;
pub const BONE_HOVER: u32 = 0xF1F4F2;
pub const ON_BONE: u32 = 0x162020;
pub const ON_BONE_2: u32 = 0x4A5753;
pub const TRAIL: u32 = 0x33403D;
pub const SELECT: u32 = 0x2A4250;
pub const SELECT_2: u32 = 0x3D6075;
pub const DANGER: u32 = 0xF0525A;
pub const DANGER_ON_BONE: u32 = 0xC42F38;
pub const DANGER_FILL: u32 = 0xD7353E;
pub const DANGER_FILL_HOVER: u32 = 0xE4434C;
pub const DANGER_WASH: u32 = 0x362224;
pub const DANGER_LINE: u32 = 0x7A3236;
pub const TILE_TEXT: u32 = 0x121817;
pub const FOLDER_METER: u32 = 0x7E8B87;
pub const GROUP_1: u32 = 0x2E3735;
pub const GROUP_2: u32 = 0x29312F;
pub const TAB_HOVER: u32 = 0x1D2322;
pub const GUTTER_TEXT: u32 = 0x4D5855;
pub const CODE_KEYWORD: u32 = 0xC6A4F2;
pub const CODE_TYPE: u32 = 0x7ACBB7;
pub const CODE_STRING: u32 = 0xDDB77C;
pub const CODE_COMMENT: u32 = 0x68746F;
pub const CODE_NUMBER: u32 = 0xE9A86B;
pub const CODE_FUNCTION: u32 = 0x8DB6F2;
pub const CODE_MACRO: u32 = 0xE796BC;
pub const CLOSE_HOVER: u32 = 0xC42B1C;
/// Text on `DANGER_FILL`.
pub const ON_DANGER: u32 = 0xFFFFFF;
/// The outline of the tile the keys are on, with `TILE_TEXT` inside it. A
/// tile wears the same colours in every theme, and so does what is drawn on
/// one: this, `tile_hover` and `hatch`.
pub const TILE_CURSOR: u32 = 0xF4F7F5;

/// The size of text in force, in hundredths of the size Estiba was drawn
/// with.
static TEXT_SIZE: AtomicU8 = AtomicU8::new(100);

/// How much larger than drawn the text is: 1.0 unless the user chose more.
pub fn text_scale() -> f32 {
    f32::from(TEXT_SIZE.load(Ordering::Relaxed)) / 100.
}

/// Puts a text size in force for everything drawn from now on. True when it
/// is another than before, which is when the window has to be drawn again.
pub fn set_text_size(percent: u8) -> bool {
    TEXT_SIZE.swap(percent, Ordering::Relaxed) != percent
}

/// A size of text, or of something that holds text and has to grow with it:
/// a line, a row, a button, an icon beside a name, a column of dates.
/// Spacing, lines, corners, meters and pictures do not go through here.
pub fn scaled(size: f32) -> Pixels {
    px(size * text_scale())
}

/// A width or height of the window as it would measure were the text at
/// 100 %. What decides whether something still fits asks with this, and
/// keeps the numbers it was drawn with.
pub fn unscaled(size: f32) -> f32 {
    size / text_scale()
}

pub fn title_bar_h() -> f32 {
    36. * text_scale()
}

pub fn toolbar_h() -> f32 {
    44. * text_scale()
}

pub fn status_h() -> f32 {
    28. * text_scale()
}

pub fn viewer_bar_h() -> f32 {
    40. * text_scale()
}

pub fn row_h() -> f32 {
    26. * text_scale()
}

pub fn column_head_h() -> f32 {
    26. * text_scale()
}

pub fn tree_row_h() -> f32 {
    24. * text_scale()
}

pub fn rail_w() -> f32 {
    216. * text_scale()
}

/// The rail when the window is too narrow for its names.
pub const RAIL_NARROW_W: f32 = 52.;

/// Whether a window this wide is narrow: the rail shrinks to icons, and the
/// toolbar, the legend and the status bar shorten.
pub fn narrow(width: f32) -> bool {
    unscaled(width) < 1200.
}

/// Whether a window this wide has no room for the names of the three views
/// in the toolbar. No window is at 100 %: this is the smallest one with
/// larger text.
pub fn tight(width: f32) -> bool {
    unscaled(width) < 900.
}

/// The panel beside the deletion list and beside the log. It grows with the
/// text, except in the smallest window, where the list needs the room more.
pub fn summary_w(width: f32) -> f32 {
    if tight(width) {
        340.
    } else {
        340. * text_scale()
    }
}

pub fn rail_width(width: f32) -> f32 {
    if narrow(width) {
        RAIL_NARROW_W
    } else {
        rail_w()
    }
}
/// The parent column takes this share of the width of Browse.
pub const PARENT_SHARE: f32 = 0.2;
pub const PARENT_MIN_W: f32 = 150.;
/// Each of two panes side by side takes this share.
pub const PANE_SHARE: f32 = 0.3;
pub const PANE_MIN_W: f32 = 290.;
/// The share of the list in the columns layout. In the other two the
/// preview takes it, and the list has the rest.
pub const LIST_SHARE: f32 = 0.36;
pub const PREVIEW_MIN_W: f32 = 280.;
/// The share of the preview beside two panes that are not both in columns.
pub const SPLIT_PREVIEW_SHARE: f32 = 0.25;

/// The date and type columns of the details layout, and the narrowest pane
/// that still has room for each.
pub fn detail_date_w() -> f32 {
    124. * text_scale()
}

pub fn detail_type_w() -> f32 {
    96. * text_scale()
}

/// The size meter, the gap after it and the size.
pub fn detail_size_w() -> f32 {
    40. + 64. * text_scale()
}

pub fn detail_date_from() -> f32 {
    460. * text_scale()
}

pub fn detail_type_from() -> f32 {
    560. * text_scale()
}

/// A thumbnail is at least this wide; a line of them shares out what is left.
pub const GRID_TILE_W: f32 = 116.;
pub const GRID_THUMB_H: f32 = 84.;
pub const GRID_PAD: f32 = 6.;
/// The line of the name under a thumbnail.
pub const GRID_NAME_H: f32 = 18.;

/// A thumbnail, its name and the room around them.
pub fn grid_row_h() -> f32 {
    GRID_THUMB_H + 18. + GRID_NAME_H * text_scale()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Theme {
    #[default]
    Dark,
    Light,
    /// High contrast: black surfaces, white text, lines that can be seen.
    Contrast,
}

static IN_FORCE: AtomicU8 = AtomicU8::new(Theme::Dark as u8);

pub fn theme() -> Theme {
    match IN_FORCE.load(Ordering::Relaxed) {
        1 => Theme::Light,
        2 => Theme::Contrast,
        _ => Theme::Dark,
    }
}

/// Puts a theme in force for everything drawn from now on. True when it is
/// another than before, which is when the window has to be drawn again.
pub fn set_theme(theme: Theme) -> bool {
    IN_FORCE.swap(theme as u8, Ordering::Relaxed) != theme as u8
}

/// A dark colour, and what stands in its place in the light theme and in
/// high contrast. A colour without a row is the same in all three.
///
/// `GROUP_1` has the value of `METER_TRACK` and so shares its row. The last
/// rows are the file categories: on a light surface an icon or a meter in
/// the colour of a tile is too pale to see, so there they are a deeper shade
/// of the same hue. `tile_color` gives the colour without looking here.
const SHADES: [(u32, u32, u32); 51] = [
    (CHROME, 0xDCE1DE, 0x000000),
    (HOLD, 0xF4F6F5, 0x000000),
    (DECK, 0xE8ECEA, 0x121615),
    (HOVER, 0xE2E7E4, 0x232B29),
    (RAISED, 0xFFFFFF, 0x232B29),
    (RAISED_HOVER, 0xEDF1EF, 0x37423F),
    (LINE, 0xD3DAD6, 0x75827E),
    (LINE_2, 0xB9C3BE, 0xC9D1CE),
    (METER_TRACK, 0xD9DFDC, 0x2A3230),
    (METER_TRACK_ON_BONE, 0x0C1211, 0x586360),
    (WAVE_REST, 0xB4BEBA, 0x75827E),
    (TEXT, 0x18201E, 0xFFFFFF),
    (TEXT_2, 0x55625E, 0xD5DCD9),
    (TEXT_3, 0x7D8985, 0xA9B3AF),
    (BONE, 0x1F2A28, 0xFFFFFF),
    (BONE_HOVER, 0x2F3D3A, 0xE3E8E5),
    (ON_BONE, 0xF1F4F2, 0x000000),
    (ON_BONE_2, 0xB4BFBA, 0x333D3A),
    (TRAIL, 0xD3DCD8, 0x2E3836),
    (SELECT, 0xCFE0EA, 0x153B52),
    (SELECT_2, 0x7FB0CC, 0x1D6FA3),
    (DANGER, 0xC42F38, 0xFF6B72),
    (DANGER_ON_BONE, 0xFF7A81, 0xB3202A),
    (DANGER_FILL, 0xC42F38, 0xFF6B72),
    (DANGER_FILL_HOVER, 0xAD242D, 0xFF8A90),
    (DANGER_WASH, 0xF8E1E2, 0x4A1518),
    (DANGER_LINE, 0xDFA0A4, 0xFF6B72),
    (TILE_TEXT, 0x121817, 0x000000),
    (FOLDER_METER, 0x6B7774, 0xC9D1CE),
    (GROUP_2, 0xE3E8E5, 0x1C2220),
    (TAB_HOVER, 0xE2E7E4, 0x1A201F),
    (GUTTER_TEXT, 0x97A29E, 0xA9B3AF),
    (CODE_KEYWORD, 0x6F3FB5, 0xD4B8FF),
    (CODE_TYPE, 0x0F6B5A, 0x8FE3CF),
    (CODE_STRING, 0x7A4E08, 0xF0CC8F),
    (CODE_COMMENT, 0x66726D, 0xA9B3AF),
    (CODE_NUMBER, 0x9A4A0C, 0xFFB87A),
    (CODE_FUNCTION, 0x2452AD, 0xA8CBFF),
    (CODE_MACRO, 0xA62E69, 0xFFAFD2),
    (CLOSE_HOVER, 0xF4A9A2, 0xA8200F),
    (ON_DANGER, 0xFFFFFF, 0x000000),
    (TILE_CURSOR, 0xF4F7F5, 0xFFFFFF),
    (Category::Video.color(), 0x8059AE, 0xB48CE6),
    (Category::Images.color(), 0x03806B, 0x4FBFA5),
    (Category::Audio.color(), 0x9F6804, 0xE9A23B),
    (Category::Documents.color(), 0x3D6AB8, 0x6FA0F2),
    (Category::Archives.color(), 0x8C7040, 0xCDB07E),
    (Category::Code.color(), 0x538517, 0x93C963),
    (Category::Apps.color(), 0xAB537D, 0xEB8DB8),
    (Category::System.color(), 0x566571, 0x7D8C99),
    (Category::Other.color(), 0x76675A, 0xA8978A),
];

/// What a dark colour is in `theme`.
pub fn shade_in(theme: Theme, dark: u32) -> u32 {
    if theme == Theme::Dark {
        return dark;
    }
    match SHADES.iter().find(|row| row.0 == dark) {
        Some(row) if theme == Theme::Light => row.1,
        Some(row) => row.2,
        None => dark,
    }
}

/// What a dark colour is in the theme in force, for what is not drawn by
/// GPUI.
pub fn shade(dark: u32) -> u32 {
    shade_in(theme(), dark)
}

pub fn c(hex: u32) -> Hsla {
    rgb(shade(hex)).into()
}

pub fn scrim() -> Rgba {
    rgba(match theme() {
        Theme::Dark => 0x0A0D0C9E,
        Theme::Light => 0x18201E66,
        Theme::Contrast => 0x000000C7,
    })
}

/// The colour of a category as a tile and its swatch in the legend wear it:
/// the same in every theme, with `TILE_TEXT` on it.
pub fn tile_color(category: Category) -> Hsla {
    rgb(category.color()).into()
}

/// The stripes over a tile that is marked.
pub fn hatch() -> Rgba {
    rgba(0x1216159E)
}

/// The outline of the tile under the pointer.
pub fn tile_hover() -> Rgba {
    rgba(0xFFFFFFD9)
}

/// What a file is, judged by its extension alone. Each category owns one
/// colour, used for its icon, its size meter and its treemap tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Category {
    Video,
    Images,
    Audio,
    Documents,
    Archives,
    Code,
    Apps,
    System,
    Other,
}

pub const CATEGORY_COUNT: usize = 9;

impl Category {
    pub const ALL: [Category; CATEGORY_COUNT] = [
        Category::Video,
        Category::Images,
        Category::Audio,
        Category::Documents,
        Category::Archives,
        Category::Code,
        Category::Apps,
        Category::System,
        Category::Other,
    ];

    pub const fn color(self) -> u32 {
        match self {
            Category::Video => 0xB48CE6,
            Category::Images => 0x4FBFA5,
            Category::Audio => 0xE9A23B,
            Category::Documents => 0x6FA0F2,
            Category::Archives => 0xCDB07E,
            Category::Code => 0x93C963,
            Category::Apps => 0xEB8DB8,
            Category::System => 0x7D8C99,
            Category::Other => 0xA8978A,
        }
    }

    pub fn label(self) -> &'static str {
        t(self.name())
    }

    /// For places where the full label does not fit.
    pub fn short_label(self) -> &'static str {
        t(self.short_name())
    }

    /// What it is called in English, which is also what a filter is written
    /// with.
    pub fn name(self) -> &'static str {
        match self {
            Category::Video => en!("Video"),
            Category::Images => en!("Images"),
            Category::Audio => en!("Audio"),
            Category::Documents => en!("Documents"),
            Category::Archives => en!("Archives and disk images"),
            Category::Code => en!("Code"),
            Category::Apps => en!("Apps"),
            Category::System => en!("System and libraries"),
            Category::Other => en!("Other"),
        }
    }

    pub fn short_name(self) -> &'static str {
        match self {
            Category::Archives => en!("Archives"),
            Category::System => en!("System"),
            other => other.name(),
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Category::Video => "icons/file-video.svg",
            Category::Images => "icons/file-image.svg",
            Category::Audio => "icons/file-audio.svg",
            Category::Documents => "icons/file-text.svg",
            Category::Archives => "icons/file-archive.svg",
            Category::Code => "icons/file-code.svg",
            Category::Apps => "icons/app-window.svg",
            Category::System => "icons/file-cog.svg",
            Category::Other => "icons/file.svg",
        }
    }

    /// `ext` is the extension without the dot, in any case.
    pub fn from_extension(ext: &str) -> Category {
        let mut buf = [0u8; 8];
        let bytes = ext.as_bytes();
        if bytes.is_empty() || bytes.len() > buf.len() {
            return Category::Other;
        }
        for (slot, byte) in buf.iter_mut().zip(bytes) {
            *slot = byte.to_ascii_lowercase();
        }
        let Ok(ext) = std::str::from_utf8(&buf[..bytes.len()]) else {
            return Category::Other;
        };
        match ext {
            "mp4" | "mkv" | "mov" | "avi" | "webm" | "m2ts" | "bk2" | "usm" | "wmv" | "flv"
            | "m4v" | "mpg" | "mpeg" | "3gp" | "3g2" | "mts" | "m2t" | "asf" | "ogv" | "vob"
            | "divx" => Category::Video,
            "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "heif" | "hif" | "avif" | "bmp"
            | "tif" | "tiff" | "psd" | "svg" | "lrprev" | "ico" | "arw" | "cr2" | "cr3" | "crw"
            | "dng" | "erf" | "kdc" | "mrw" | "nef" | "nrw" | "orf" | "pef" | "raf" | "raw"
            | "rw2" | "sr2" | "srw" => Category::Images,
            "flac" | "mp3" | "wav" | "m4a" | "ogg" | "opus" | "aac" | "bank" | "wem" | "wma"
            | "aiff" | "mid" => Category::Audio,
            "pdf" | "docx" | "doc" | "xlsx" | "xls" | "pptx" | "ppt" | "odt" | "txt" | "md"
            | "csv" | "epub" | "lrcat" | "rtf" | "log" | "ods" | "ott" | "ots" | "fodt"
            | "fods" | "odp" | "otp" | "pptm" | "ppsx" | "ppsm" | "potx" | "potm" | "xlsm"
            | "xltx" | "xltm" => Category::Documents,
            "zip" | "7z" | "rar" | "tar" | "gz" | "cab" | "iso" | "img" | "vhdx" | "vhd"
            | "wim" | "esd" | "msp" | "crate" | "xz" | "bz2" | "zst" | "tgz" | "pak" | "vmdk" => {
                Category::Archives
            }
            "rs" | "ts" | "js" | "jsx" | "tsx" | "py" | "c" | "h" | "cpp" | "hpp" | "cc" | "go"
            | "json" | "toml" | "yml" | "yaml" | "lock" | "ps1" | "asar" | "rlib" | "rmeta"
            | "pdb" | "o" | "d" | "cs" | "java" | "kt" | "swift" | "rb" | "php" | "html"
            | "css" | "scss" | "xml" | "sh" | "sql" | "lua" | "map" | "obj" | "lib" | "wasm"
            | "ipynb" | "vue" | "svelte" | "mjs" | "cjs" | "ini" | "cfg" | "conf" => Category::Code,
            "exe" | "msi" | "msix" | "appx" | "bat" | "cmd" | "com" | "lnk" => Category::Apps,
            "dll" | "sys" | "mui" | "cat" | "manifest" | "drv" | "node" | "ocx" | "etl" | "dat"
            | "bin" | "tmp" | "cache" => Category::System,
            _ => Category::Other,
        }
    }

    pub fn from_name(name: &str) -> Category {
        match name.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() => Category::from_extension(ext),
            _ => Category::Other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const THEMES: [Theme; 3] = [Theme::Dark, Theme::Light, Theme::Contrast];

    /// The contrast of two colours as WCAG counts it, from 1 to 21.
    fn contrast(one: u32, other: u32) -> f32 {
        let light = |hex: u32| {
            let part = |shift: u32| {
                let value = ((hex >> shift) & 0xFF) as f32 / 255.;
                if value <= 0.03928 {
                    value / 12.92
                } else {
                    ((value + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0)
        };
        let (one, other) = (light(one), light(other));
        (one.max(other) + 0.05) / (one.min(other) + 0.05)
    }

    #[test]
    fn every_colour_has_a_row_and_no_row_is_there_twice() {
        let named = [
            CHROME,
            HOLD,
            DECK,
            HOVER,
            RAISED,
            RAISED_HOVER,
            LINE,
            LINE_2,
            METER_TRACK,
            METER_TRACK_ON_BONE,
            WAVE_REST,
            TEXT,
            TEXT_2,
            TEXT_3,
            BONE,
            BONE_HOVER,
            ON_BONE,
            ON_BONE_2,
            TRAIL,
            SELECT,
            SELECT_2,
            DANGER,
            DANGER_ON_BONE,
            DANGER_FILL,
            DANGER_FILL_HOVER,
            DANGER_WASH,
            DANGER_LINE,
            TILE_TEXT,
            FOLDER_METER,
            GROUP_1,
            GROUP_2,
            TAB_HOVER,
            GUTTER_TEXT,
            CODE_KEYWORD,
            CODE_TYPE,
            CODE_STRING,
            CODE_COMMENT,
            CODE_NUMBER,
            CODE_FUNCTION,
            CODE_MACRO,
            CLOSE_HOVER,
            ON_DANGER,
            TILE_CURSOR,
        ];
        let categories = Category::ALL.map(Category::color);
        for colour in named.iter().chain(&categories) {
            assert!(
                SHADES.iter().any(|row| row.0 == *colour),
                "{colour:06X} has no row"
            );
        }
        for (at, row) in SHADES.iter().enumerate() {
            assert!(
                SHADES[..at].iter().all(|other| other.0 != row.0),
                "{:06X} has two rows",
                row.0
            );
        }
        assert_eq!(shade_in(Theme::Dark, TEXT), TEXT);
        assert_eq!(shade_in(Theme::Light, TEXT), 0x18201E);
        assert_eq!(shade_in(Theme::Contrast, TEXT), 0xFFFFFF);
        assert_eq!(shade_in(Theme::Light, 0x123456), 0x123456);
    }

    #[test]
    fn text_can_be_read_on_every_surface_of_every_theme() {
        for theme in THEMES {
            let on =
                |text: u32, surface: u32| contrast(shade_in(theme, text), shade_in(theme, surface));
            let high = theme == Theme::Contrast;
            for surface in [CHROME, HOLD, DECK, HOVER, RAISED, TRAIL, SELECT, GROUP_1] {
                assert!(on(TEXT, surface) >= 7., "{theme:?} text on {surface:06X}");
                let least = if high { 7. } else { 4.1 };
                assert!(
                    on(TEXT_2, surface) >= least,
                    "{theme:?} text-2 on {surface:06X}: {}",
                    on(TEXT_2, surface)
                );
            }
            for surface in [CHROME, HOLD, DECK] {
                let least = if high { 7. } else { 2.7 };
                assert!(
                    on(TEXT_3, surface) >= least,
                    "{theme:?} text-3 on {surface:06X}: {}",
                    on(TEXT_3, surface)
                );
                let least = if high { 6.5 } else { 4.1 };
                assert!(
                    on(DANGER, surface) >= least,
                    "{theme:?} danger on {surface:06X}: {}",
                    on(DANGER, surface)
                );
                for code in [
                    CODE_KEYWORD,
                    CODE_TYPE,
                    CODE_STRING,
                    CODE_NUMBER,
                    CODE_FUNCTION,
                    CODE_MACRO,
                ] {
                    assert!(on(code, surface) >= 4.5, "{theme:?} code {code:06X}");
                }
            }
            assert!(on(ON_BONE, BONE) >= 7., "{theme:?} on-bone");
            assert!(on(ON_BONE_2, BONE) >= 4.5, "{theme:?} on-bone-2");
            assert!(on(DANGER_ON_BONE, BONE) >= 4.4, "{theme:?} danger on bone");
            assert!(on(ON_DANGER, DANGER_FILL) >= 4.5, "{theme:?} on danger");
            assert!(
                on(ON_DANGER, DANGER_FILL_HOVER) >= 4.,
                "{theme:?} on danger"
            );
            if high {
                for surface in [CHROME, HOLD, DECK] {
                    assert!(on(LINE, surface) >= 3., "a line on {surface:06X}");
                    assert!(on(LINE_2, surface) >= 7., "a border on {surface:06X}");
                }
            }
        }
    }

    #[test]
    fn a_category_can_be_seen_on_every_surface_and_read_on_its_tile() {
        for theme in THEMES {
            for category in Category::ALL {
                let tile = category.color();
                assert!(
                    contrast(shade_in(theme, TILE_TEXT), tile) >= 4.4,
                    "{theme:?} the label on a tile of {category:?}"
                );
                let ink = shade_in(theme, tile);
                for surface in [
                    CHROME,
                    HOLD,
                    DECK,
                    HOVER,
                    RAISED,
                    TRAIL,
                    SELECT,
                    METER_TRACK,
                ] {
                    let seen = contrast(ink, shade_in(theme, surface));
                    assert!(
                        seen >= 3.,
                        "{theme:?} {category:?} on {surface:06X}: {seen}"
                    );
                }
            }
        }
    }

    #[test]
    fn categories_by_extension() {
        assert_eq!(Category::from_name("holiday.MP4"), Category::Video);
        assert_eq!(Category::from_name("main.rs"), Category::Code);
        assert_eq!(Category::from_name("ubuntu.iso"), Category::Archives);
        assert_eq!(Category::from_name("README"), Category::Other);
        assert_eq!(Category::from_name(".gitignore"), Category::Other);
        assert_eq!(
            Category::from_name("weird.extensionthatislong"),
            Category::Other
        );
    }
}
