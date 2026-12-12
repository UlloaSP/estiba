//! Reading a picture file into pixels the screen can take, without GPUI.
//!
//! Photos come out upright, the way the camera says it was held, and an
//! animation comes out as all its frames. The kinds only Windows has a codec
//! for go through `wic`. Drawings (SVG) are not read here: GPUI makes those
//! into pixels itself.

use std::{fs::File, io::BufReader, path::Path, sync::atomic::AtomicBool};

use image::{
    AnimationDecoder, DynamicImage, Frame, ImageDecoder, ImageFormat, ImageReader, Limits,
    RgbaImage, codecs::gif::GifDecoder, imageops, metadata::Orientation,
};
use smallvec::SmallVec;

use crate::lang::en;
use crate::wic;

pub const UNREADABLE: &str = en!("This image could not be read.");
pub const UNDECODABLE: &str = en!("This image could not be decoded.");

/// A picture with a longer side is made smaller before it is drawn: a
/// graphics card takes no texture much larger than this.
const LONGEST_SIDE: u32 = 8192;
/// The most the frames of an animation may take in memory. One that needs
/// more shows its first frame.
const ANIMATION_BYTES: usize = 256 << 20;

/// Frames, and the width and height of the picture in the file.
pub type Pixels = (SmallVec<[Frame; 1]>, (u32, u32));

/// The frames of a photo or an animation, turned, in the order of colours
/// the screen takes, and the size of the picture in the file.
pub fn read(path: &Path, turns: u8) -> Result<Pixels, &'static str> {
    // The photos of phones and the raw files of cameras are read by Windows,
    // and come back upright and blue first.
    if wic::reads(path) {
        let picture = wic::read(path, LONGEST_SIDE, &AtomicBool::new(false))?;
        let frame = Frame::new(turned(picture.pixels, turns));
        return Ok((SmallVec::from_buf([frame]), picture.size));
    }
    let mut reader = ImageReader::open(path)
        .and_then(ImageReader::with_guessed_format)
        .map_err(|_| UNREADABLE)?;
    if reader.format() == Some(ImageFormat::Gif) {
        let file = File::open(path).map_err(|_| UNREADABLE)?;
        let decoder = GifDecoder::new(BufReader::new(file)).map_err(|_| UNDECODABLE)?;
        let size = decoder.dimensions();
        let mut frames = SmallVec::new();
        let mut bytes = 0;
        for frame in decoder.into_frames() {
            // A file cut short still shows the frames that are whole.
            let Ok(frame) = frame else { break };
            let delay = frame.delay();
            let pixels = for_screen(turned(frame.into_buffer(), turns));
            bytes += pixels.as_raw().len();
            if bytes > ANIMATION_BYTES && !frames.is_empty() {
                frames.truncate(1);
                break;
            }
            frames.push(Frame::from_parts(pixels, 0, 0, delay));
        }
        if frames.is_empty() {
            return Err(UNDECODABLE);
        }
        return Ok((frames, size));
    }
    let mut limits = Limits::default();
    limits.max_alloc = Some(1 << 30);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|_| UNDECODABLE)?;
    // A camera held on its side says so in the file instead of turning the
    // pixels.
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut picture = DynamicImage::from_decoder(decoder).map_err(|_| UNDECODABLE)?;
    picture.apply_orientation(orientation);
    let size = (picture.width(), picture.height());
    let mut pixels = picture.into_rgba8();
    let longest = size.0.max(size.1);
    if longest > LONGEST_SIDE {
        let smaller = |side: u32| {
            ((u64::from(side) * u64::from(LONGEST_SIDE)) / u64::from(longest)).max(1) as u32
        };
        pixels = imageops::thumbnail(&pixels, smaller(size.0), smaller(size.1));
    }
    let frame = Frame::new(for_screen(turned(pixels, turns)));
    Ok((SmallVec::from_buf([frame]), size))
}

pub fn turned(pixels: RgbaImage, turns: u8) -> RgbaImage {
    match turns % 4 {
        1 => imageops::rotate90(&pixels),
        2 => imageops::rotate180(&pixels),
        3 => imageops::rotate270(&pixels),
        _ => pixels,
    }
}

/// Red and blue change places: the screen takes blue first.
fn for_screen(mut pixels: RgbaImage) -> RgbaImage {
    let (colours, _) = pixels.as_chunks_mut::<4>();
    for colour in colours {
        colour.swap(0, 2);
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turning_swaps_the_sides() {
        let mut pixels = RgbaImage::new(3, 2);
        pixels.put_pixel(0, 0, image::Rgba([1, 2, 3, 255]));
        let right = turned(pixels.clone(), 1);
        assert_eq!(right.dimensions(), (2, 3));
        // The top left corner goes to the top right.
        assert_eq!(right.get_pixel(1, 0).0, [1, 2, 3, 255]);
        assert_eq!(for_screen(pixels).get_pixel(0, 0).0, [3, 2, 1, 255]);
    }

    #[test]
    fn a_picture_is_read_turned_and_blue_first() {
        // Two pixels side by side, red then green.
        let folder = std::env::temp_dir().join(format!("estiba-photo-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("two.png");
        let mut pixels = RgbaImage::new(2, 1);
        pixels.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        pixels.put_pixel(1, 0, image::Rgba([0, 255, 0, 255]));
        pixels.save(&file).unwrap();

        let (frames, size) = read(&file, 0).unwrap();
        assert_eq!(size, (2, 1));
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].buffer().get_pixel(0, 0).0, [0, 0, 255, 255]);

        // Turned once to the right, the red pixel is on top.
        let (frames, size) = read(&file, 1).unwrap();
        assert_eq!(size, (2, 1));
        assert_eq!(frames[0].buffer().dimensions(), (1, 2));
        assert_eq!(frames[0].buffer().get_pixel(0, 0).0, [0, 0, 255, 255]);

        std::fs::write(&file, b"not a picture").unwrap();
        assert_eq!(read(&file, 0).err(), Some(UNDECODABLE));
        assert_eq!(read(&folder.join("gone.png"), 0).err(), Some(UNREADABLE));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
