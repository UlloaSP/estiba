//! The treemap as a picture file.
//!
//! GPUI draws only into its window, so the picture is drawn a second time
//! here, with GDI, from the same tiles and the same colours.

use std::{
    fs::File,
    io::{self, BufWriter},
    path::Path,
};

use windows::{
    Win32::{
        Foundation::{COLORREF, RECT},
        Graphics::Gdi::{
            ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS,
            CreateCompatibleDC, CreateDIBSection, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET,
            DIB_RGB_COLORS, DRAW_TEXT_FORMAT, DT_END_ELLIPSIS, DT_NOPREFIX, DT_PATH_ELLIPSIS,
            DT_RIGHT, DT_SINGLELINE, DeleteDC, DeleteObject, DrawTextW, FillRect, GdiFlush,
            HBITMAP, HDC, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS, SelectObject, SetBkMode,
            SetTextColor, TRANSPARENT,
        },
    },
    core::w,
};

use crate::{
    files::format_size,
    lang::t,
    scan::Scan,
    theme::{self, GROUP_1, GROUP_2, HOLD, LINE_2, TEXT, TEXT_2, TILE_TEXT, Theme},
    treemap::{FREE_SPACE, Rect, Tile, TileKind},
};

/// The height of the line of text above the map.
pub const CAPTION_H: f32 = 26.;

pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// Three bytes a pixel: red, green, blue.
    pub rgb: Vec<u8>,
}

fn colorref(hex: u32) -> COLORREF {
    COLORREF(((hex & 0xFF) << 16) | (hex & 0xFF00) | ((hex >> 16) & 0xFF))
}

/// `over` at `alpha` on top of `under`.
fn blend(over: u32, under: u32, alpha: f32) -> u32 {
    let channel = |shift: u32| {
        let over = ((over >> shift) & 0xFF) as f32;
        let under = ((under >> shift) & 0xFF) as f32;
        ((over * alpha + under * (1. - alpha)).round() as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    before: HGDIOBJ,
    bits: *const u8,
    width: i32,
    height: i32,
    scale: f32,
    regular: HFONT,
    bold: HFONT,
}

impl Canvas {
    fn new(width: f32, height: f32, scale: f32) -> Option<Canvas> {
        let width = (width * scale).round() as i32;
        let height = (height * scale).round() as i32;
        if width <= 0 || height <= 0 {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // Negative: the first row is the top one.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let font = |weight: i32| unsafe {
            CreateFontW(
                -(11. * scale).round() as i32,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                ANTIALIASED_QUALITY,
                0,
                w!("Segoe UI"),
            )
        };
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return None;
            }
            let mut bits = std::ptr::null_mut();
            let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(dc);
                return None;
            };
            let before = SelectObject(dc, bitmap.into());
            SetBkMode(dc, TRANSPARENT);
            Some(Canvas {
                dc,
                bitmap,
                before,
                bits: bits as *const u8,
                width,
                height,
                scale,
                regular: font(400),
                bold: font(600),
            })
        }
    }

    fn pixels(&self, rect: Rect) -> RECT {
        RECT {
            left: (rect.x * self.scale).round() as i32,
            top: (rect.y * self.scale).round() as i32,
            right: ((rect.x + rect.w) * self.scale).round() as i32,
            bottom: ((rect.y + rect.h) * self.scale).round() as i32,
        }
    }

    fn fill(&self, rect: Rect, hex: u32) {
        let pixels = self.pixels(rect);
        if pixels.right <= pixels.left || pixels.bottom <= pixels.top {
            return;
        }
        unsafe {
            let brush = CreateSolidBrush(colorref(hex));
            FillRect(self.dc, &pixels, brush);
            let _ = DeleteObject(brush.into());
        }
    }

    /// One line of text, cut short with an ellipsis where it does not fit.
    fn text(&self, text: &str, x: f32, y: f32, width: f32, bold: bool, hex: u32) {
        self.line(text, x, y, width, bold, hex, DT_END_ELLIPSIS);
    }

    #[allow(clippy::too_many_arguments)]
    fn line(
        &self,
        text: &str,
        x: f32,
        y: f32,
        width: f32,
        bold: bool,
        hex: u32,
        how: DRAW_TEXT_FORMAT,
    ) {
        if width < 8. {
            return;
        }
        let mut pixels = self.pixels(Rect {
            x,
            y,
            w: width,
            h: 16.,
        });
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let before = SelectObject(self.dc, if bold { self.bold } else { self.regular }.into());
            SetTextColor(self.dc, colorref(hex));
            DrawTextW(
                self.dc,
                &mut wide,
                &mut pixels,
                DT_SINGLELINE | DT_NOPREFIX | how,
            );
            SelectObject(self.dc, before);
        }
    }

    fn finish(self) -> Picture {
        let count = self.width as usize * self.height as usize;
        let mut rgb = Vec::with_capacity(count * 3);
        unsafe {
            let _ = GdiFlush();
            let bgra = std::slice::from_raw_parts(self.bits, count * 4);
            for pixel in bgra.as_chunks::<4>().0 {
                rgb.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
            }
        }
        Picture {
            width: self.width as u32,
            height: self.height as u32,
            rgb,
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.before);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteObject(self.regular.into());
            let _ = DeleteObject(self.bold.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Draws `tiles`, laid out for a map `width` by `height`, under a line with
/// the `place` the map is of on the left and `facts` about it on the right.
/// `scale` is how many pixels one unit of the layout takes. `None` when
/// Windows would not give a surface to draw on. The colours are those of the
/// theme in force, as the map in the window has them.
#[allow(clippy::too_many_arguments)]
pub fn draw(
    scan: &Scan,
    tiles: &[Tile],
    width: f32,
    height: f32,
    scale: f32,
    free: u64,
    place: &str,
    facts: &str,
) -> Option<Picture> {
    draw_in(
        theme::theme(),
        scan,
        tiles,
        width,
        height,
        scale,
        free,
        place,
        facts,
    )
}

#[allow(clippy::too_many_arguments)]
fn draw_in(
    worn: Theme,
    scan: &Scan,
    tiles: &[Tile],
    width: f32,
    height: f32,
    scale: f32,
    free: u64,
    place: &str,
    facts: &str,
) -> Option<Picture> {
    let canvas = Canvas::new(width, height + CAPTION_H, scale)?;
    let of = |dark: u32| theme::shade_in(worn, dark);
    canvas.fill(
        Rect {
            x: 0.,
            y: 0.,
            w: width,
            h: height + CAPTION_H,
        },
        of(HOLD),
    );
    let facts_width = (facts.chars().count() as f32 * 7.).min(width * 0.6);
    let place_width = width - facts_width - 24.;
    canvas.line(
        place,
        6.,
        6.,
        place_width,
        false,
        of(TEXT),
        DT_PATH_ELLIPSIS,
    );
    canvas.line(
        facts,
        width - facts_width - 6.,
        6.,
        facts_width,
        false,
        of(TEXT_2),
        DT_RIGHT | DT_END_ELLIPSIS,
    );

    for tile in tiles {
        let rect = Rect {
            y: tile.rect.y + CAPTION_H,
            ..tile.rect
        };
        let face = Rect {
            w: rect.w - 1.,
            h: rect.h - 1.,
            ..rect
        };
        match tile.kind {
            TileKind::Group { depth, header } => {
                canvas.fill(rect, of(if depth <= 1 { GROUP_1 } else { GROUP_2 }));
                if header {
                    let info = scan.node(tile.node);
                    let label = format!("{}  {}", info.name, format_size(info.size));
                    canvas.text(
                        &label,
                        rect.x + 4.,
                        rect.y + 1.,
                        rect.w - 8.,
                        false,
                        of(TEXT_2),
                    );
                }
            }
            TileKind::Leaf if tile.node == FREE_SPACE => {
                canvas.fill(rect, of(LINE_2));
                canvas.fill(
                    Rect {
                        x: rect.x + 1.,
                        y: rect.y + 1.,
                        w: rect.w - 2.,
                        h: rect.h - 2.,
                    },
                    of(HOLD),
                );
                if rect.w >= 58. && rect.h >= 34. {
                    let width = rect.w - 10.;
                    canvas.text(
                        t("Free space"),
                        rect.x + 5.,
                        rect.y + 3.,
                        width,
                        true,
                        of(TEXT_2),
                    );
                    let size = format_size(free);
                    canvas.text(&size, rect.x + 5., rect.y + 16., width, false, of(TEXT_2));
                }
            }
            TileKind::Rest => {
                let color = scan.node(tile.node).category.color();
                canvas.fill(face, blend(color, of(GROUP_2), 0.55));
            }
            TileKind::Leaf => {
                if rect.w < 2. || rect.h < 2. {
                    continue;
                }
                let info = scan.node(tile.node);
                canvas.fill(face, info.category.color());
                if rect.w >= 58. && rect.h >= 17. {
                    let width = rect.w - 9.;
                    let ink = of(TILE_TEXT);
                    canvas.text(&info.name, rect.x + 4., rect.y + 2., width, true, ink);
                    if rect.h >= 30. {
                        let size = format_size(info.size);
                        canvas.text(&size, rect.x + 4., rect.y + 15., width, false, ink);
                    }
                }
            }
        }
    }
    Some(canvas.finish())
}

pub fn write_png(picture: &Picture, path: &Path) -> io::Result<()> {
    let mut encoder = png::Encoder::new(
        BufWriter::new(File::create(path)?),
        picture.width,
        picture.height,
    );
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(io::Error::other)?;
    writer
        .write_image_data(&picture.rgb)
        .map_err(io::Error::other)?;
    writer.finish().map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{scan, treemap};
    use std::fs;

    #[test]
    fn the_picture_has_the_tiles_in_their_colours() {
        let dir = std::env::temp_dir().join(format!("estiba-picture-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("film.mp4"), vec![0u8; 9000]).unwrap();
        let scan = scan::scan(&dir, &scan::Progress::default()).unwrap();
        fs::remove_dir_all(&dir).unwrap();

        let area = Rect {
            x: 0.,
            y: 0.,
            w: 200.,
            h: 100.,
        };
        let tiles = treemap::layout(&scan, scan::ROOT, area, 0, 1.);
        let drawn =
            |worn: Theme| draw_in(worn, &scan, &tiles, 200., 100., 2., 0, "film", "9 KB").unwrap();
        let picture = drawn(Theme::Dark);
        assert_eq!((picture.width, picture.height), (400, 252));
        assert_eq!(picture.rgb.len(), 400 * 252 * 3);

        let at = |x: usize, y: usize| {
            let start = (y * 400 + x) * 3;
            [
                picture.rgb[start],
                picture.rgb[start + 1],
                picture.rgb[start + 2],
            ]
        };
        // The only file fills the map, in the colour of video, below the
        // caption's strip.
        assert_eq!(at(300, 200), [0xB4, 0x8C, 0xE6]);
        assert_eq!(at(398, 2), [0x1A, 0x20, 0x1F]);

        // In another theme the tile is the same and what is around it is not.
        let picture = drawn(Theme::Light);
        let at = |x: usize, y: usize| {
            let start = (y * 400 + x) * 3;
            [
                picture.rgb[start],
                picture.rgb[start + 1],
                picture.rgb[start + 2],
            ]
        };
        assert_eq!(at(300, 200), [0xB4, 0x8C, 0xE6]);
        assert_eq!(at(398, 2), [0xF4, 0xF6, 0xF5]);
    }
}
