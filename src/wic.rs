//! Pictures read by the codecs Windows has, for the kinds Estiba has no
//! decoder of its own for: the photos of phones (HEIC, AVIF) and the raw
//! files of cameras. Without GPUI.
//!
//! Windows ships none of these codecs for certain. They are extensions from
//! the Microsoft Store, and a picture whose extension is missing says which.

use std::{
    fs::File,
    path::Path,
    sync::{
        Once,
        atomic::{AtomicBool, Ordering},
    },
};

use image::{DynamicImage, RgbaImage, metadata::Orientation};
use windows::{
    Win32::{
        Foundation::GENERIC_READ,
        Graphics::Imaging::{
            CLSID_WICImagingFactory, GUID_ContainerFormatHeif, GUID_ContainerFormatRaw,
            GUID_WICPixelFormat32bppBGRA, IWICBitmapFrameDecode, IWICImagingFactory,
            WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
            WICDecodeMetadataCacheOnDemand,
        },
        System::Com::{
            CLSCTX_INPROC_SERVER, CoCreateInstance, CoIncrementMTAUsage,
            StructuredStorage::{PROPVARIANT, PropVariantToUInt32WithDefault},
        },
    },
    core::{HSTRING, w},
};

use crate::lang::en;
use crate::photo::{UNDECODABLE, UNREADABLE};

/// What a read that was told to stop comes back with. Nobody shows it.
pub const STOPPED: &str = en!("Stopped.");

/// The kinds of picture read here, by what Windows needs to read them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Heic,
    Avif,
    Raw,
}

impl Kind {
    pub fn of(name: &str) -> Option<Kind> {
        let (_, extension) = name.rsplit_once('.')?;
        Some(match extension.to_ascii_lowercase().as_str() {
            "heic" | "heif" | "hif" => Kind::Heic,
            "avif" => Kind::Avif,
            "arw" | "cr2" | "cr3" | "crw" | "dng" | "erf" | "kdc" | "mrw" | "nef" | "nrw"
            | "orf" | "pef" | "raf" | "raw" | "rw2" | "sr2" | "srw" => Kind::Raw,
            _ => return None,
        })
    }

    /// What to say when Windows has no codec for the kind.
    pub fn needs(self) -> &'static str {
        match self {
            Kind::Heic => {
                en!(
                    "Windows shows this photo once it has the HEIF Image Extensions and the HEVC \
                 Video Extensions from the Microsoft Store."
                )
            }
            Kind::Avif => {
                en!(
                    "Windows shows this picture once it has the HEIF Image Extensions and the AV1 \
                 Video Extension from the Microsoft Store."
                )
            }
            Kind::Raw => {
                en!(
                    "Windows shows this photo once it has the Raw Image Extension from the \
                 Microsoft Store."
                )
            }
        }
    }
}

/// Whether the file is of a kind read here, going by its name.
pub fn reads(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| Kind::of(name).is_some())
}

pub struct Picture {
    /// Upright, four bytes a pixel, blue first as the screen takes them.
    pub pixels: RgbaImage,
    /// The width and height of the picture in the file, upright.
    pub size: (u32, u32),
}

/// The picture in a file, no longer than `longest` on either side. `stop` is
/// looked at between the steps: the decoding itself runs to its end.
pub fn read(path: &Path, longest: u32, stop: &AtomicBool) -> Result<Picture, &'static str> {
    let name = path.file_name().and_then(|name| name.to_str());
    let kind = name.and_then(Kind::of).ok_or(UNDECODABLE)?;
    File::open(path).map_err(|_| UNREADABLE)?;
    let stopped = || stop.load(Ordering::Relaxed);
    // Windows hands these objects only to a thread that has joined COM, and
    // the threads this runs on come and go.
    static COM: Once = Once::new();
    COM.call_once(|| unsafe {
        let _ = CoIncrementMTAUsage();
    });
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|_| UNDECODABLE)?;
        let decoder = factory
            .CreateDecoderFromFilename(
                &HSTRING::from(path.as_os_str()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .map_err(|_| {
                if has_codec(&factory, kind) {
                    UNDECODABLE
                } else {
                    kind.needs()
                }
            })?;
        // The photo is there and its codec is not: the extension that reads
        // the file hands the picture inside to one for video.
        let or_codec = |error: windows::core::Error| {
            if kind != Kind::Raw && (error.code().0 as u32) >> 16 == 0xC00D {
                kind.needs()
            } else {
                UNDECODABLE
            }
        };
        let frame = decoder.GetFrame(0).map_err(or_codec)?;
        let (mut width, mut height) = (0, 0);
        frame
            .GetSize(&mut width, &mut height)
            .map_err(|_| UNDECODABLE)?;
        if width == 0 || height == 0 {
            return Err(UNDECODABLE);
        }
        let (wide, high) = fitted((width, height), longest);
        let scaler = factory.CreateBitmapScaler().map_err(|_| UNDECODABLE)?;
        scaler
            .Initialize(&frame, wide, high, WICBitmapInterpolationModeFant)
            .map_err(or_codec)?;
        let converter = factory.CreateFormatConverter().map_err(|_| UNDECODABLE)?;
        converter
            .Initialize(
                &scaler,
                &GUID_WICPixelFormat32bppBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.,
                WICBitmapPaletteTypeCustom,
            )
            .map_err(or_codec)?;
        if stopped() {
            return Err(STOPPED);
        }
        let mut bytes = vec![0; wide as usize * high as usize * 4];
        converter
            .CopyPixels(std::ptr::null(), wide * 4, &mut bytes)
            .map_err(or_codec)?;
        if stopped() {
            return Err(STOPPED);
        }
        let pixels = RgbaImage::from_raw(wide, high, bytes).ok_or(UNDECODABLE)?;
        // A phone's photo comes out of its codec upright. A camera's raw
        // file comes out as the sensor saw it, and says how it was held.
        let held = match kind {
            Kind::Raw => held(&frame),
            Kind::Heic | Kind::Avif => Orientation::NoTransforms,
        };
        let mut picture = DynamicImage::ImageRgba8(pixels);
        picture.apply_orientation(held);
        let size = if picture.width() == wide {
            (width, height)
        } else {
            (height, width)
        };
        Ok(Picture {
            pixels: picture.into_rgba8(),
            size,
        })
    }
}

/// Whether Windows has a codec for the kind at all.
unsafe fn has_codec(factory: &IWICImagingFactory, kind: Kind) -> bool {
    let container = match kind {
        Kind::Heic | Kind::Avif => &GUID_ContainerFormatHeif,
        Kind::Raw => &GUID_ContainerFormatRaw,
    };
    unsafe { factory.CreateDecoder(container, std::ptr::null()).is_ok() }
}

/// How the camera was held, as the file says it.
unsafe fn held(frame: &IWICBitmapFrameDecode) -> Orientation {
    unsafe {
        let mut value = PROPVARIANT::default();
        let read = frame.GetMetadataQueryReader().and_then(|reader| {
            reader.GetMetadataByName(w!("System.Photo.Orientation"), &mut value)
        });
        if read.is_err() {
            return Orientation::NoTransforms;
        }
        let held = PropVariantToUInt32WithDefault(&value, 1);
        Orientation::from_exif(held as u8).unwrap_or(Orientation::NoTransforms)
    }
}

/// The size made to fit in a square of `longest`, and never larger than it is.
fn fitted(size: (u32, u32), longest: u32) -> (u32, u32) {
    let longer = size.0.max(size.1);
    if longer <= longest {
        return size;
    }
    let smaller = |side: u32| ((u64::from(side) * u64::from(longest)) / u64::from(longer)).max(1);
    (smaller(size.0) as u32, smaller(size.1) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kind_comes_from_the_name() {
        assert_eq!(Kind::of("IMG_0001.HEIC"), Some(Kind::Heic));
        assert_eq!(Kind::of("fox.avif"), Some(Kind::Avif));
        assert_eq!(Kind::of("a.b.nef"), Some(Kind::Raw));
        assert_eq!(Kind::of("holiday.jpg"), None);
        assert_eq!(Kind::of("heic"), None);
        assert!(reads(Path::new(r"C:\photos\one.dng")));
        assert!(!reads(Path::new(r"C:\photos\one.png")));
    }

    #[test]
    fn a_picture_is_made_to_fit_and_never_enlarged() {
        assert_eq!(fitted((800, 600), 1600), (800, 600));
        assert_eq!(fitted((8736, 5856), 1600), (1600, 1072));
        assert_eq!(fitted((3024, 4032), 1600), (1200, 1600));
        assert_eq!(fitted((40000, 2), 1600), (1600, 1));
    }

    #[test]
    fn what_is_not_a_picture_says_so() {
        let folder = std::env::temp_dir().join(format!("estiba-wic-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let stop = AtomicBool::new(false);
        let gone = read(&folder.join("gone.heic"), 1600, &stop);
        assert_eq!(gone.err(), Some(UNREADABLE));
        // Either Windows has the codec and cannot read this, or it has not
        // and says what is missing.
        let file = folder.join("not.heic");
        std::fs::write(&file, b"not a picture").unwrap();
        let reason = read(&file, 1600, &stop).err();
        assert!(reason == Some(UNDECODABLE) || reason == Some(Kind::Heic.needs()));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
