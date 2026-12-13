//! The pages of a PDF as pictures, drawn by the reader that Windows ships.
//! Every call opens the file, does its work and lets go of the file, so a
//! PDF in the preview is never held open.

use std::{path::Path, sync::Once};

use windows::{
    Data::Pdf::{PdfDocument, PdfPageRenderOptions},
    Storage::{
        StorageFile,
        Streams::{DataReader, InMemoryRandomAccessStream},
    },
    Win32::System::Com::CoIncrementMTAUsage,
    core::{GUID, HRESULT, HSTRING},
};

use crate::lang::en;

pub const LOCKED: &str = en!("This PDF asks for a password.");
pub const UNREADABLE: &str = en!("Windows cannot show this PDF.");

/// What Windows answers when a document wants a password.
const WRONG_PASSWORD: HRESULT = HRESULT(0x8007052B_u32 as i32);
/// `BitmapEncoder.BmpEncoderId`. A bitmap needs no decoder on the way back.
const AS_BITMAP: GUID = GUID::from_u128(0x69be8bb4_d66d_47c8_865a_ed1589433782);
/// A page is measured in 96ths of an inch.
const MM_PER_UNIT: f32 = 25.4 / 96.;

/// How long a document is, and how large its pages are.
pub struct Outline {
    pub pages: u32,
    /// Width and height of the first pages, in 96ths of an inch: as many of
    /// them as were asked for.
    pub sizes: Vec<(f32, f32)>,
}

pub struct Page {
    /// Width and height of the paper, in 96ths of an inch.
    pub size: (f32, f32),
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// A size in 96ths of an inch, in millimetres.
pub fn millimetres(size: (f32, f32)) -> (f32, f32) {
    (size.0 * MM_PER_UNIT, size.1 * MM_PER_UNIT)
}

/// Counts the pages and measures the first `measured` of them.
pub fn outline(path: &Path, measured: u32) -> Result<Outline, &'static str> {
    join_com();
    measure(path, measured).map_err(in_words)
}

/// Draws the page at `index` `width` pixels wide, or narrower where that
/// would take more than `pixels` of them.
pub fn render(path: &Path, index: u32, width: u32, pixels: u32) -> Result<Page, &'static str> {
    join_com();
    draw(path, index, width, pixels).map_err(in_words)
}

/// Windows hands these objects only to a thread that has joined COM, and the
/// threads this runs on come and go.
fn join_com() {
    static COM: Once = Once::new();
    COM.call_once(|| unsafe {
        let _ = CoIncrementMTAUsage();
    });
}

fn in_words(error: windows::core::Error) -> &'static str {
    if error.code() == WRONG_PASSWORD {
        LOCKED
    } else {
        UNREADABLE
    }
}

fn open(path: &Path) -> windows::core::Result<PdfDocument> {
    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))?.join()?;
    PdfDocument::LoadFromFileAsync(&file)?.join()
}

fn measure(path: &Path, measured: u32) -> windows::core::Result<Outline> {
    let document = open(path)?;
    let pages = document.PageCount()?;
    let mut sizes = Vec::with_capacity(pages.min(measured) as usize);
    for index in 0..pages.min(measured) {
        let size = document.GetPage(index)?.Size()?;
        sizes.push((size.Width, size.Height));
    }
    Ok(Outline { pages, sizes })
}

fn draw(path: &Path, index: u32, width: u32, pixels: u32) -> windows::core::Result<Page> {
    let document = open(path)?;
    let page = document.GetPage(index)?;
    let size = page.Size()?;
    let (width, height) = scale(size.Width, size.Height, width, pixels);

    let options = PdfPageRenderOptions::new()?;
    options.SetDestinationWidth(width)?;
    options.SetDestinationHeight(height)?;
    options.SetBitmapEncoderId(AS_BITMAP)?;
    let stream = InMemoryRandomAccessStream::new()?;
    page.RenderWithOptionsToStreamAsync(&stream, &options)?
        .join()?;

    let length = u32::try_from(stream.Size()?).unwrap_or(0);
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    reader.LoadAsync(length)?.join()?;
    let mut bitmap = vec![0u8; length as usize];
    reader.ReadBytes(&mut bitmap)?;
    let (width, height, bgra) =
        read_bitmap(&bitmap).ok_or_else(|| windows::core::Error::from(HRESULT(-1)))?;
    Ok(Page {
        size: (size.Width, size.Height),
        width,
        height,
        bgra,
    })
}

/// The size in pixels of a page drawn `wanted` pixels wide, or as wide as
/// `pixels` of them allow.
fn scale(width: f32, height: f32, wanted: u32, pixels: u32) -> (u32, u32) {
    let shape = height.max(1.) / width.max(1.);
    let widest = (pixels as f32 / shape).sqrt();
    let across = (wanted as f32).min(widest).max(1.);
    (
        across.round() as u32,
        ((across * shape).round() as u32).max(1),
    )
}

/// Reads an uncompressed bitmap of 24 or 32 bits a pixel into rows of blue,
/// green, red and a full alpha, top row first.
fn read_bitmap(file: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let number = |at: usize| Some(u32::from_le_bytes(file.get(at..at + 4)?.try_into().ok()?));
    if file.get(..2)? != b"BM" {
        return None;
    }
    let pixels = number(10)? as usize;
    let width = number(18)? as i32;
    let rows = number(22)? as i32;
    let bytes = match number(28)? & 0xFFFF {
        24 => 3,
        32 => 4,
        _ => return None,
    };
    // 0 is no compression, and 3 only says where each colour sits.
    if !matches!(number(30)?, 0 | 3) || width <= 0 || rows == 0 {
        return None;
    }
    let (width, height) = (width as usize, rows.unsigned_abs() as usize);
    let stride = (width * bytes).div_ceil(4) * 4;
    let mut bgra = Vec::with_capacity(width * height * 4);
    for row in 0..height {
        // A bitmap with a positive height starts at its bottom row.
        let row = if rows > 0 { height - 1 - row } else { row };
        let line = file.get(pixels + row * stride..pixels + row * stride + width * bytes)?;
        for pixel in line.chunks_exact(bytes) {
            bgra.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
        }
    }
    Some((width as u32, height as u32, bgra))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_keeps_its_shape() {
        assert_eq!(scale(595., 842., 1000, 4_000_000), (1000, 1415));
        assert_eq!(scale(842., 595., 1000, 4_000_000), (1000, 707));
        assert_eq!(scale(0., 0., 1000, 4_000_000), (1000, 1000));
    }

    #[test]
    fn a_page_never_takes_more_pixels_than_allowed() {
        let (width, height) = scale(595., 842., 4000, 4_000_000);
        assert!(width * height <= 4_010_000, "{width} by {height}");
        assert_eq!((width as f32 * 842. / 595.).round() as u32, height);
        // A strip a hundred times as long as wide is cut down too.
        let (width, height) = scale(100., 10_000., 2000, 4_000_000);
        assert_eq!((width, height), (200, 20_000));
        assert_eq!(scale(0., 0., 0, 4_000_000), (1, 1));
    }

    fn bitmap(width: i32, height: i32, bits: u16, rows: &[u8]) -> Vec<u8> {
        let mut file = b"BM".to_vec();
        file.extend_from_slice(&[0; 8]);
        file.extend_from_slice(&54u32.to_le_bytes());
        file.extend_from_slice(&40u32.to_le_bytes());
        file.extend_from_slice(&width.to_le_bytes());
        file.extend_from_slice(&height.to_le_bytes());
        file.extend_from_slice(&1u16.to_le_bytes());
        file.extend_from_slice(&bits.to_le_bytes());
        file.extend_from_slice(&[0; 24]);
        file.extend_from_slice(rows);
        file
    }

    #[test]
    fn a_bitmap_is_read_top_row_first() {
        // Two rows of one pixel, 24 bits each, padded to four bytes.
        let upwards = bitmap(1, 2, 24, &[1, 2, 3, 0, 4, 5, 6, 0]);
        assert_eq!(
            read_bitmap(&upwards),
            Some((1, 2, vec![4, 5, 6, 255, 1, 2, 3, 255]))
        );
        let downwards = bitmap(1, -2, 32, &[1, 2, 3, 0, 4, 5, 6, 0]);
        assert_eq!(
            read_bitmap(&downwards),
            Some((1, 2, vec![1, 2, 3, 255, 4, 5, 6, 255]))
        );
        assert_eq!(read_bitmap(&upwards[..upwards.len() - 2]), None);
        assert_eq!(read_bitmap(b"not a bitmap"), None);
    }
}
