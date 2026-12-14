//! An Office document as what the preview shows of it: Word, Excel and
//! PowerPoint files old and new, their OpenDocument cousins, and RTF.
//! Without GPUI.
//!
//! A Word document of today and an OpenDocument text are read by `docx` and
//! `odt` into the paper they print on, a presentation (pptx, odp) into
//! slides by `pptx` and `odp`, and a workbook (xlsx, ods) into sheets by
//! `xlsx` and `ods`. A text document that the first two make nothing of is
//! read into a page by `ooxml` and `odf`, with its headings, lists, tables
//! and pictures. The rest, and a file those make nothing of, are read as
//! Windows reads them for its own search: it ships a filter for each of
//! these kinds, and gives the words and where a paragraph ends. Nothing of
//! the look of the document
//! comes with them.

use std::{
    ffi::c_void,
    path::Path,
    sync::{
        Once,
        atomic::{AtomicBool, Ordering},
    },
};

use windows::{
    Win32::{
        Storage::IndexServer::{
            CHUNK_EOC, CHUNK_EOP, CHUNK_EOS, CHUNK_EOW, CHUNK_TEXT, FILTER_E_EMBEDDING_UNAVAILABLE,
            FILTER_E_LINK_UNAVAILABLE, FILTER_E_PASSWORD, FILTER_S_LAST_TEXT,
            IFILTER_INIT_APPLY_INDEX_ATTRIBUTES, IFILTER_INIT_CANON_HYPHENS,
            IFILTER_INIT_CANON_PARAGRAPHS, IFILTER_INIT_CANON_SPACES,
            IFILTER_INIT_HARD_LINE_BREAKS, IFilter, LoadIFilter, STAT_CHUNK,
        },
        System::Com::{CoIncrementMTAUsage, StructuredStorage::PRSPEC_PROPID},
    },
    core::{GUID, HSTRING, IUnknown, Interface, PWSTR},
};

use crate::{
    docx,
    lang::en,
    markdown::{Block, Part, Rich},
    odf, odp, ods, odt, ooxml,
    paper::Paper,
    pptx,
    sheet::Feed,
    slides::Reader,
    xlsx,
};

pub const UNREADABLE: &str = en!("Windows could not read the text of this document.");
pub const LOCKED: &str = en!("This document asks for a password.");
pub const WORDLESS: &str = en!("This document has no text.");
/// What a read that was told to stop comes back with. Nobody shows it.
pub const STOPPED: &str = en!("Stopped.");

/// The most text taken from a document. A longer one shows its start.
const MOST_LETTERS: usize = 200_000;
const MOST_PARAGRAPHS: usize = 3_000;

/// The property a filter gives the body of a document as.
const STORAGE: GUID = GUID::from_u128(0xb725f130_47ef_101a_a5f1_02608c9eebac);
const CONTENTS: u32 = 19;

/// Whether the file is a document read here, going by its name.
pub fn reads(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, extension)| {
        matches!(
            extension.to_ascii_lowercase().as_str(),
            "doc"
                | "docx"
                | "docm"
                | "dotx"
                | "dotm"
                | "rtf"
                | "odt"
                | "ott"
                | "fodt"
                | "xls"
                | "xlsx"
                | "xlsm"
                | "xltx"
                | "xltm"
                | "ods"
                | "ots"
                | "fods"
                | "ppt"
                | "pptx"
                | "pptm"
                | "ppsx"
                | "ppsm"
                | "potx"
                | "potm"
                | "odp"
                | "otp"
        )
    })
}

#[derive(Debug, Default, PartialEq)]
pub struct Text {
    pub paragraphs: Vec<String>,
    /// There was more than is taken.
    pub cut: bool,
}

/// Gathers what a filter gives into paragraphs.
#[derive(Default)]
struct Gathered {
    text: Text,
    open: String,
    letters: usize,
}

impl Gathered {
    fn full(&self) -> bool {
        self.letters >= MOST_LETTERS || self.text.paragraphs.len() >= MOST_PARAGRAPHS
    }

    fn end_paragraph(&mut self) {
        let paragraph = self.open.trim();
        if !paragraph.is_empty() {
            self.letters += paragraph.len();
            self.text.paragraphs.push(paragraph.to_string());
        }
        self.open.clear();
    }

    /// What separates words keeps them apart, and no more than once.
    fn space(&mut self) {
        if !self.open.is_empty() && !self.open.ends_with(' ') {
            self.open.push(' ');
        }
    }

    fn add(&mut self, words: &str) {
        for letter in words.chars() {
            match letter {
                '\r' | '\n' | '\u{b}' | '\u{c}' | '\u{2028}' | '\u{2029}' => self.end_paragraph(),
                '\t' | '\u{a0}' => self.space(),
                // The marks a filter leaves around the cells of a table.
                '\u{fff9}'..='\u{fffc}' => self.space(),
                ' ' => self.space(),
                // Signs from a font of symbols, which no other font can draw.
                '\u{e000}'..='\u{f8ff}' => {}
                letter if letter.is_control() => self.space(),
                letter => self.open.push(letter),
            }
        }
    }

    fn done(mut self) -> Text {
        self.end_paragraph();
        self.text
    }
}

/// The kind of presentation a file says it is, of those that are read
/// here.
fn deck_kind(path: &Path) -> Option<bool> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "pptx" | "pptm" | "ppsx" | "ppsm" | "potx" | "potm" => Some(true),
        "odp" | "otp" => Some(false),
        _ => None,
    }
}

/// Whether a file is a presentation of a kind that is read here.
pub fn is_deck(path: &Path) -> bool {
    deck_kind(path).is_some()
}

/// Opens such a presentation for `serve`, which asks it for the slides it
/// wants for as long as it wants any. `None` for any other file, and for
/// one that is not what its name says: `serve` is not called then.
pub fn deck(path: &Path, serve: &mut dyn FnMut(&mut dyn Reader)) -> Option<()> {
    match deck_kind(path)? {
        true => pptx::open(path, serve),
        false => odp::open(path, serve),
    }
}

/// The sheets of a workbook of a kind that is read here, as far as the
/// first rows of the one it was last on: the rest is read as it is asked
/// for. `None` for any other file, and for one that is not what its name
/// says.
pub fn book(path: &Path, stop: &AtomicBool) -> Result<Option<Feed>, &'static str> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("xlsx" | "xlsm" | "xltx" | "xltm") => Ok(xlsx::read(path, stop)),
        Some("ods" | "ots" | "fods") => ods::read(path, stop).map_err(|odf::Locked| LOCKED),
        _ => Ok(None),
    }
}

/// The kind of text document a file says it is, of those that are read
/// with their look.
fn paper_kind(path: &Path) -> Option<bool> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "docx" | "docm" | "dotx" | "dotm" => Some(true),
        "odt" | "ott" | "fodt" => Some(false),
        _ => None,
    }
}

/// Whether a file is a text document of a kind that is read with its
/// look, as the paper it prints on.
pub fn is_paper(path: &Path) -> bool {
    paper_kind(path).is_some()
}

/// Reads such a document a block at a time, for whoever lays it out as it
/// comes: `sink` is given the paper each time it has gained a block, takes
/// what it wants of it, and says whether to go on. What comes back is the
/// paper with what `sink` did not take. `None` for any other file, and
/// for one that is not what its name says: such a one is read as a page.
pub fn paper(
    path: &Path,
    stop: &AtomicBool,
    sink: &mut dyn FnMut(&mut Paper) -> bool,
) -> Result<Option<Paper>, &'static str> {
    match paper_kind(path) {
        Some(true) => Ok(docx::open(path, stop, sink)),
        Some(false) => odt::open(path, stop, sink).map_err(|odf::Locked| LOCKED),
        None => Ok(None),
    }
}

/// The blocks of a document, and whether there was more than is taken.
pub fn page(path: &Path, stop: &AtomicBool) -> Result<(Vec<Block>, bool), &'static str> {
    if let Some(page) = ooxml::read(path, stop) {
        return Ok((page.blocks, page.cut));
    }
    match odf::read(path, stop) {
        Ok(Some(page)) => return Ok((page.blocks, page.cut)),
        Ok(None) => {}
        Err(odf::Locked) => return Err(LOCKED),
    }
    if stop.load(Ordering::Relaxed) {
        return Err(STOPPED);
    }
    let text = text(path, stop)?;
    let blocks = text
        .paragraphs
        .into_iter()
        .map(|paragraph| Block {
            depth: 0,
            marker: None,
            quoted: false,
            part: Part::Paragraph(Rich::plain(paragraph)),
        })
        .collect();
    Ok((blocks, text.cut))
}

/// The text of a document. `stop` is looked at between the pieces the filter
/// hands over.
fn text(path: &Path, stop: &AtomicBool) -> Result<Text, &'static str> {
    // Windows hands these objects only to a thread that has joined COM, and
    // the threads this runs on come and go.
    static COM: Once = Once::new();
    COM.call_once(|| unsafe {
        let _ = CoIncrementMTAUsage();
    });
    let or_locked = |code: windows::core::HRESULT| {
        if code == FILTER_E_PASSWORD {
            LOCKED
        } else {
            UNREADABLE
        }
    };
    unsafe {
        let mut raw: *mut c_void = std::ptr::null_mut();
        LoadIFilter(
            &HSTRING::from(path.as_os_str()),
            None::<&IUnknown>,
            &mut raw,
        )
        .map_err(|error| or_locked(error.code()))?;
        if raw.is_null() {
            return Err(UNREADABLE);
        }
        let filter: IFilter = IUnknown::from_raw(raw).cast().map_err(|_| UNREADABLE)?;
        let asked = IFILTER_INIT_CANON_PARAGRAPHS.0
            | IFILTER_INIT_HARD_LINE_BREAKS.0
            | IFILTER_INIT_CANON_HYPHENS.0
            | IFILTER_INIT_CANON_SPACES.0
            | IFILTER_INIT_APPLY_INDEX_ATTRIBUTES.0;
        let mut given = 0;
        let started = windows::core::HRESULT(filter.Init(asked as u32, &[], &mut given));
        if started.is_err() {
            return Err(or_locked(started));
        }
        let mut gathered = Gathered::default();
        let mut buffer = vec![0u16; 8192];
        loop {
            if stop.load(Ordering::Relaxed) {
                return Err(STOPPED);
            }
            if gathered.full() {
                gathered.text.cut = true;
                break;
            }
            let mut chunk = STAT_CHUNK::default();
            let got = windows::core::HRESULT(filter.GetChunk(&mut chunk));
            if got == FILTER_E_EMBEDDING_UNAVAILABLE || got == FILTER_E_LINK_UNAVAILABLE {
                continue;
            }
            if got == FILTER_E_PASSWORD && gathered.text.paragraphs.is_empty() {
                return Err(LOCKED);
            }
            if got.is_err() {
                break;
            }
            let property = chunk.attribute.psProperty;
            // A property with a name instead of a number comes with a string
            // that is the filter's own: freeing it corrupts the heap.
            let body = property.ulKind == PRSPEC_PROPID
                && chunk.attribute.guidPropSet == STORAGE
                && property.Anonymous.propid == CONTENTS;
            if !body || chunk.flags.0 & CHUNK_TEXT.0 == 0 {
                continue;
            }
            if chunk.breakType == CHUNK_EOP || chunk.breakType == CHUNK_EOC {
                gathered.end_paragraph();
            } else if chunk.breakType == CHUNK_EOS || chunk.breakType == CHUNK_EOW {
                gathered.space();
            }
            let mut words = Vec::new();
            loop {
                // Some filters end the text with a zero past the count they were
                // given.
                let mut count = buffer.len() as u32 - 1;
                let read =
                    windows::core::HRESULT(filter.GetText(&mut count, PWSTR(buffer.as_mut_ptr())));
                if read.is_err() {
                    break;
                }
                words.extend_from_slice(&buffer[..(count as usize).min(buffer.len())]);
                if read == FILTER_S_LAST_TEXT || words.len() > MOST_LETTERS {
                    break;
                }
            }
            gathered.add(&String::from_utf16_lossy(&words));
        }
        let text = gathered.done();
        if text.paragraphs.is_empty() {
            return Err(WORDLESS);
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_filter_gives_becomes_paragraphs() {
        let mut gathered = Gathered::default();
        gathered.add("A title\r\nFirst  words,\tthen");
        gathered.space();
        gathered.add("more.\u{b}cell\u{7}cell\u{f0e0}");
        gathered.add("\u{fff9}one\u{fffa}two\u{fffb}\r\r");
        gathered.add("  last ");
        assert_eq!(
            gathered.done().paragraphs,
            vec![
                "A title",
                "First words, then more.",
                "cell cell one two",
                "last"
            ]
        );
    }

    #[test]
    fn documents_are_known_by_their_names() {
        assert!(reads("Report.DOCX") && reads("sums.ods") && reads("talk.ppt"));
        assert!(reads("talk.odp") && reads("Template.OTP") && reads("show.ppsx"));
        assert!(!reads("notes.txt") && !reads("docx"));
    }
}
