//! The small picture Windows keeps for a file, the one Explorer shows in its
//! thumbnail views: photos, videos, and whatever else has a handler installed.
//! Windows draws it once and remembers it, and for a file that lives in the
//! cloud it asks the provider instead of downloading the file.

use std::{ffi::c_void, mem::size_of, path::Path, sync::Once};

use windows::{
    Win32::{
        Foundation::SIZE,
        Graphics::Gdi::{
            BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS,
            DeleteDC, DeleteObject, GetDIBits, GetObjectW, HBITMAP,
        },
        System::Com::CoIncrementMTAUsage,
        UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_THUMBNAILONLY},
    },
    core::HSTRING,
};

pub struct Thumbnail {
    pub width: u32,
    pub height: u32,
    /// Four bytes a pixel: blue, green, red, and alpha that the colours are
    /// not multiplied by.
    pub bgra: Vec<u8>,
}

/// The thumbnail of a file, no larger than `side` either way. `None` when
/// Windows has none to give: the file gets its icon instead.
pub fn read(path: &Path, side: u32) -> Option<Thumbnail> {
    // Windows hands these objects only to a thread that has joined COM, and
    // the threads this runs on come and go.
    static COM: Once = Once::new();
    COM.call_once(|| unsafe {
        let _ = CoIncrementMTAUsage();
    });
    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None).ok()?;
        let side = side as i32;
        let bitmap = factory
            .GetImage(SIZE { cx: side, cy: side }, SIIGBF_THUMBNAILONLY)
            .ok()?;
        let thumbnail = pixels(bitmap);
        let _ = DeleteObject(bitmap.into());
        thumbnail
    }
}

unsafe fn pixels(bitmap: HBITMAP) -> Option<Thumbnail> {
    let mut shape = BITMAP::default();
    let read = unsafe {
        GetObjectW(
            bitmap.into(),
            size_of::<BITMAP>() as i32,
            Some(&mut shape as *mut BITMAP as *mut c_void),
        )
    };
    if read == 0 || shape.bmWidth <= 0 || shape.bmHeight <= 0 {
        return None;
    }
    let (width, height) = (shape.bmWidth as u32, shape.bmHeight as u32);
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: shape.bmWidth,
            // Negative: the first row is the top one.
            biHeight: -shape.bmHeight,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bgra = vec![0u8; width as usize * height as usize * 4];
    let rows = unsafe {
        let screen = CreateCompatibleDC(None);
        let rows = GetDIBits(
            screen,
            bitmap,
            0,
            height,
            Some(bgra.as_mut_ptr() as *mut c_void),
            &mut info,
            DIB_RGB_COLORS,
        );
        let _ = DeleteDC(screen);
        rows
    };
    if rows != height as i32 {
        return None;
    }
    straighten(&mut bgra);
    Some(Thumbnail {
        width,
        height,
        bgra,
    })
}

/// Windows gives colours already multiplied by their alpha, and for a picture
/// with no transparency it may leave every alpha at zero.
fn straighten(bgra: &mut [u8]) {
    let pixels = bgra.as_chunks_mut::<4>().0;
    let opaque = pixels.iter().all(|pixel| pixel[3] == 0);
    for pixel in pixels {
        match pixel[3] {
            _ if opaque => pixel[3] = 255,
            0 | 255 => {}
            alpha => {
                for colour in &mut pixel[..3] {
                    *colour = (*colour as u32 * 255 / alpha as u32).min(255) as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_come_out_unmultiplied() {
        // Half-transparent white, stored multiplied.
        let mut half = [128, 128, 128, 128, 0, 0, 0, 0];
        straighten(&mut half);
        assert_eq!(half, [255, 255, 255, 128, 0, 0, 0, 0]);

        // No alpha at all means a picture with no transparency.
        let mut solid = [10, 20, 30, 0, 40, 50, 60, 0];
        straighten(&mut solid);
        assert_eq!(solid, [10, 20, 30, 255, 40, 50, 60, 255]);
    }
}
