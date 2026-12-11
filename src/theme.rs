//! Colour and size tokens. `design/DESIGN.md` is the source of truth.

use gpui::{Hsla, Rgba, rgb, rgba};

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

pub const TITLE_BAR_H: f32 = 36.;
pub const TOOLBAR_H: f32 = 44.;
pub const STATUS_H: f32 = 28.;
pub const VIEWER_BAR_H: f32 = 40.;
pub const ROW_H: f32 = 26.;
pub const COLUMN_HEAD_H: f32 = 26.;
pub const TREE_ROW_H: f32 = 24.;
pub const RAIL_W: f32 = 216.;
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
pub const DETAIL_DATE_W: f32 = 124.;
pub const DETAIL_TYPE_W: f32 = 96.;
/// The size meter, the gap after it and the size.
pub const DETAIL_SIZE_W: f32 = 104.;
pub const DETAIL_DATE_FROM: f32 = 460.;
pub const DETAIL_TYPE_FROM: f32 = 560.;
/// A thumbnail is at least this wide; a line of them shares out what is left.
pub const GRID_TILE_W: f32 = 116.;
pub const GRID_ROW_H: f32 = 120.;
pub const GRID_THUMB_H: f32 = 84.;
pub const GRID_PAD: f32 = 6.;

pub fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

pub fn scrim() -> Rgba {
    rgba(0x0A0D0C9E)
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

    pub fn color(self) -> u32 {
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
        match self {
            Category::Video => "Video",
            Category::Images => "Images",
            Category::Audio => "Audio",
            Category::Documents => "Documents",
            Category::Archives => "Archives and disk images",
            Category::Code => "Code",
            Category::Apps => "Apps",
            Category::System => "System and libraries",
            Category::Other => "Other",
        }
    }

    /// For places where the full label does not fit.
    pub fn short_label(self) -> &'static str {
        match self {
            Category::Archives => "Archives",
            Category::System => "System",
            other => other.label(),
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
            | "m4v" | "mpg" | "mpeg" => Category::Video,
            "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "heif" | "hif" | "avif" | "bmp"
            | "tif" | "tiff" | "psd" | "svg" | "lrprev" | "ico" | "arw" | "cr2" | "cr3" | "crw"
            | "dng" | "erf" | "kdc" | "mrw" | "nef" | "nrw" | "orf" | "pef" | "raf" | "raw"
            | "rw2" | "sr2" | "srw" => Category::Images,
            "flac" | "mp3" | "wav" | "m4a" | "ogg" | "opus" | "aac" | "bank" | "wem" | "wma"
            | "aiff" | "mid" => Category::Audio,
            "pdf" | "docx" | "doc" | "xlsx" | "xls" | "pptx" | "ppt" | "odt" | "txt" | "md"
            | "csv" | "epub" | "lrcat" | "rtf" | "log" => Category::Documents,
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
