//! The pages of a PDF as pictures, drawn by the reader that Windows ships.
//! Every call opens the file, draws one page and lets go of the file, so a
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

pub struct Page {
    /// How many pages the document has.
    pub pages: u32,
    /// Which one this is, from zero.
    pub index: u32,
    /// Width and height of the paper, in millimetres.
    pub paper: (f32, f32),
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// Draws the page at `index`, or the last one if the document is shorter,
/// with its longer side `long_side` pixels long.
pub fn render(path: &Path, index: u32, long_side: u32) -> Result<Page, &'static str> {
    // Windows hands these objects only to a thread that has joined COM, and
    // the threads this runs on come and go.
    static COM: Once = Once::new();
    COM.call_once(|| unsafe {
        let _ = CoIncrementMTAUsage();
    });
    draw(path, index, long_side).map_err(|error| {
        if error.code() == WRONG_PASSWORD {
            LOCKED
        } else {
            UNREADABLE
        }
    })
}

fn draw(path: &Path, index: u32, long_side: u32) -> windows::core::Result<Page> {
    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))?.join()?;
    let document = PdfDocument::LoadFromFileAsync(&file)?.join()?;
    let pages = document.PageCount()?;
    let index = index.min(pages.saturating_sub(1));
    let page = document.GetPage(index)?;
    let size = page.Size()?;
    let (width, height) = scale(size.Width, size.Height, long_side);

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
        pages,
        index,
        paper: (size.Width * MM_PER_UNIT, size.Height * MM_PER_UNIT),
        width,
        height,
        bgra,
    })
}

/// The size in pixels of a page whose longer side is `long_side`.
fn scale(width: f32, height: f32, long_side: u32) -> (u32, u32) {
    let longest = width.max(height).max(1.);
    let side = |length: f32| ((length / longest * long_side as f32).round() as u32).max(1);
    (side(width), side(height))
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
        assert_eq!(scale(595., 842., 1600), (1131, 1600));
        assert_eq!(scale(842., 595., 1600), (1600, 1131));
        assert_eq!(scale(0., 0., 1600), (1, 1));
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
