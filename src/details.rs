//! What a photo says about itself, the camera, the moment and the place, and
//! the names of the codecs of music and video. Windows reads all of it, for
//! every format it has a handler for, and this asks Windows.

use std::{
    path::Path,
    sync::Once,
    time::{Duration, SystemTime},
};

use windows::{
    Win32::{
        Foundation::PROPERTYKEY,
        System::{
            Com::{
                CoIncrementMTAUsage, CoTaskMemFree,
                StructuredStorage::{
                    PROPVARIANT, PropVariantToDoubleVector, PropVariantToDoubleWithDefault,
                    PropVariantToFileTime, PropVariantToStringAlloc,
                    PropVariantToUInt32WithDefault,
                },
            },
            Variant::PSTF_UTC,
        },
        UI::Shell::PropertiesSystem::{
            GPS_DEFAULT, IPropertyStore, PSGetPropertyKeyFromName,
            SHGetPropertyStoreFromParsingName,
        },
    },
    core::{HSTRING, PCWSTR, w},
};

use crate::files;
use crate::lang::t;

/// What is known of a photo. Any part may be missing: a screenshot has a
/// size and nothing else.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Photo {
    /// Width and height in pixels, as the picture is stored.
    pub size: Option<(u32, u32)>,
    pub maker: String,
    pub model: String,
    pub lens: String,
    pub taken: Option<SystemTime>,
    /// Seconds the shutter was open.
    pub exposure: Option<f64>,
    pub f_number: Option<f64>,
    pub iso: Option<u32>,
    /// Millimetres.
    pub focal_length: Option<f64>,
    /// Latitude and longitude in degrees, north and east above zero.
    pub place: Option<(f64, f64)>,
}

impl Photo {
    /// The lines for the list of facts of the preview, in the order they
    /// are shown.
    pub fn facts(&self) -> Vec<(&'static str, String)> {
        let mut facts = Vec::new();
        if let Some((width, height)) = self.size {
            facts.push((t("Dimensions"), format!("{width} \u{d7} {height}")));
        }
        let camera = camera(&self.maker, &self.model);
        if !camera.is_empty() {
            facts.push((t("Camera"), camera));
        }
        if !self.lens.is_empty() {
            facts.push((t("Lens"), self.lens.clone()));
        }
        if self.taken.is_some() {
            facts.push((t("Taken"), files::format_time(self.taken)));
        }
        let exposure = exposure(self.exposure, self.f_number, self.iso, self.focal_length);
        if !exposure.is_empty() {
            facts.push((t("Exposure"), exposure));
        }
        if let Some((latitude, longitude)) = self.place {
            facts.push((t("Place"), place(latitude, longitude)));
        }
        facts
    }
}

/// The maker and the model as one name. Many cameras repeat the maker in
/// the model: "Canon" and "Canon EOS 5D".
fn camera(maker: &str, model: &str) -> String {
    let said = model.to_lowercase();
    let first = maker.split_whitespace().next().unwrap_or("");
    if maker.is_empty() || (!first.is_empty() && said.starts_with(&first.to_lowercase())) {
        model.to_string()
    } else if model.is_empty() {
        maker.to_string()
    } else {
        format!("{maker} {model}")
    }
}

/// A number with at most one decimal, and none when it is a whole number.
fn short(number: f64) -> String {
    let text = format!("{number:.1}");
    text.strip_suffix(".0").map(str::to_string).unwrap_or(text)
}

fn exposure(
    seconds: Option<f64>,
    f_number: Option<f64>,
    iso: Option<u32>,
    focal_length: Option<f64>,
) -> String {
    let mut parts = Vec::new();
    match seconds {
        Some(seconds) if seconds > 0. && seconds < 1. => {
            parts.push(format!("1/{} s", (1. / seconds).round()));
        }
        Some(seconds) if seconds >= 1. => parts.push(format!("{} s", short(seconds))),
        _ => {}
    }
    if let Some(f_number) = f_number.filter(|&number| number > 0.) {
        parts.push(format!("f/{}", short(f_number)));
    }
    if let Some(iso) = iso.filter(|&iso| iso > 0) {
        parts.push(format!("ISO {iso}"));
    }
    if let Some(length) = focal_length.filter(|&length| length > 0.) {
        parts.push(format!("{} mm", short(length)));
    }
    parts.join(", ")
}

/// A place as degrees with the letter of its half of the world. Five
/// decimals tell places a metre apart.
fn place(latitude: f64, longitude: f64) -> String {
    let side = |degrees: f64, above: char, below: char| {
        format!(
            "{:.5}\u{b0} {}",
            degrees.abs(),
            if degrees < 0. { below } else { above }
        )
    };
    format!(
        "{}, {}",
        side(latitude, 'N', 'S'),
        side(longitude, 'E', 'W')
    )
}

/// Degrees, minutes and seconds as degrees, below zero for south and west.
fn degrees(parts: [f64; 3], half: &str) -> Option<f64> {
    let degrees = parts[0] + parts[1] / 60. + parts[2] / 3600.;
    if !degrees.is_finite() || degrees.abs() > 180. {
        return None;
    }
    let below = matches!(half.trim().chars().next(), Some('S' | 's' | 'W' | 'w'));
    Some(if below { -degrees } else { degrees })
}

/// The threads this runs on come and go, and Windows hands these objects
/// only to a thread that has joined COM.
fn join_com() {
    static COM: Once = Once::new();
    COM.call_once(|| unsafe {
        let _ = CoIncrementMTAUsage();
    });
}

/// Reads what the file says about the photo in it. A file Windows cannot
/// read as a picture gives a `Photo` with nothing in it.
pub fn photo(path: &Path) -> Photo {
    join_com();
    unsafe {
        let Ok(store) = SHGetPropertyStoreFromParsingName::<_, _, IPropertyStore>(
            &HSTRING::from(path.as_os_str()),
            None,
            GPS_DEFAULT,
        ) else {
            return Photo::default();
        };
        let value = |name: PCWSTR| -> Option<PROPVARIANT> {
            let mut key = PROPERTYKEY::default();
            PSGetPropertyKeyFromName(name, &mut key).ok()?;
            store.GetValue(&key).ok()
        };
        let text = |name: PCWSTR| -> String {
            let Some(words) = value(name).and_then(|value| PropVariantToStringAlloc(&value).ok())
            else {
                return String::new();
            };
            let text = words.to_string().unwrap_or_default();
            CoTaskMemFree(Some(words.0 as *const _));
            text.trim().to_string()
        };
        let number = |name: PCWSTR| -> Option<f64> {
            let number = PropVariantToDoubleWithDefault(&value(name)?, f64::NAN);
            number.is_finite().then_some(number)
        };
        let whole = |name: PCWSTR| -> Option<u32> {
            let number = PropVariantToUInt32WithDefault(&value(name)?, 0);
            (number > 0).then_some(number)
        };
        let angle = |name: PCWSTR, half: PCWSTR| -> Option<f64> {
            let mut parts = [0.; 3];
            let mut count = 0;
            PropVariantToDoubleVector(&value(name)?, &mut parts, &mut count).ok()?;
            (count == 3).then(|| degrees(parts, &text(half))).flatten()
        };
        let taken = value(w!("System.Photo.DateTaken"))
            .and_then(|value| PropVariantToFileTime(&value, PSTF_UTC).ok())
            .and_then(|time| {
                let ticks = (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
                since_1601(ticks)
            });
        Photo {
            size: whole(w!("System.Image.HorizontalSize"))
                .zip(whole(w!("System.Image.VerticalSize"))),
            maker: text(w!("System.Photo.CameraManufacturer")),
            model: text(w!("System.Photo.CameraModel")),
            lens: text(w!("System.Photo.LensModel")),
            taken,
            exposure: number(w!("System.Photo.ExposureTime")),
            f_number: number(w!("System.Photo.FNumber")),
            iso: whole(w!("System.Photo.ISOSpeed")),
            focal_length: number(w!("System.Photo.FocalLength")),
            place: angle(w!("System.GPS.Latitude"), w!("System.GPS.LatitudeRef")).zip(angle(
                w!("System.GPS.Longitude"),
                w!("System.GPS.LongitudeRef"),
            )),
        }
    }
}

/// A time Windows counts in tenths of a microsecond since 1601.
fn since_1601(ticks: u64) -> Option<SystemTime> {
    const TO_1970: u64 = 116_444_736_000_000_000;
    let ticks = ticks.checked_sub(TO_1970)?;
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_nanos(ticks.checked_mul(100)?))
}

/// The name people know a codec by, from the way Windows writes it: a GUID
/// whose first part is the four letters of a video codec, or the number of
/// an audio format. Empty for one that has no name here.
pub fn codec(written: &str) -> String {
    let written = written.trim().trim_matches(['{', '}']).to_ascii_uppercase();
    let name = match written.as_str() {
        "E06D802C-DB46-11CF-B4D1-00805F6CBBEA" => "Dolby Digital",
        "A7FB87AF-2D02-42FB-A4D4-05CD93843BDD" => "Dolby Digital Plus",
        "E06D8026-DB46-11CF-B4D1-00805F6CBBEA" => "MPEG-2",
        "E436EB81-524F-11CE-9F53-0020AF0BA770" => "MPEG-1",
        _ => "",
    };
    if !name.is_empty() {
        return name.to_string();
    }
    // Every other format is its own number in front of the same ending.
    let Some(number) = written
        .strip_suffix("-0000-0010-8000-00AA00389B71")
        .and_then(|first| u32::from_str_radix(first, 16).ok())
    else {
        return String::new();
    };
    if number < 0x1_0000 {
        return match number {
            0x0001 => "PCM",
            0x0003 => t("PCM, floating point"),
            0x0002 | 0x0011 => "ADPCM",
            0x0006 => "A-law",
            0x0007 => "\u{b5}-law",
            0x0050 => t("MPEG audio"),
            0x0055 => "MP3",
            0x00FF | 0x1600 | 0x1602 | 0x1610 => "AAC",
            0x0160..=0x0162 => "Windows Media Audio",
            0x0163 => t("Windows Media Audio, lossless"),
            0x2000 => "Dolby Digital",
            0x2001 => "DTS",
            0x6C61 => "Apple Lossless",
            0x674F..=0x6771 => "Vorbis",
            0x704F => "Opus",
            0x7361 => "AMR",
            0xF1AC => "FLAC",
            _ => "",
        }
        .to_string();
    }
    let letters: String = number
        .to_le_bytes()
        .into_iter()
        .map(|byte| (byte as char).to_ascii_uppercase())
        .collect();
    match letters.as_str() {
        "H264" | "AVC1" | "X264" => "H.264",
        "HEVC" | "HVC1" | "HEV1" | "H265" => "HEVC",
        "AV01" => "AV1",
        "VP80" => "VP8",
        "VP90" => "VP9",
        "MP4V" | "MP4S" | "M4S2" | "XVID" | "DIVX" | "DX50" => "MPEG-4",
        "MP42" | "MP43" => "Microsoft MPEG-4",
        "WMV1" | "WMV2" | "WMV3" => "Windows Media Video",
        "WVC1" => "VC-1",
        "MJPG" => "Motion JPEG",
        "H263" => "H.263",
        "MPG1" => "MPEG-1",
        "MPG2" => "MPEG-2",
        "DVSD" | "DVHD" | "DVSL" | "DV25" | "DV50" => "DV",
        "APCH" | "APCN" | "APCS" | "APCO" | "AP4H" => "ProRes",
        "FLAC" => "FLAC",
        "OPUS" => "Opus",
        // Four letters that are a name nobody here has heard of.
        _ if letters.chars().all(|letter| letter.is_ascii_alphanumeric()) => &letters,
        _ => "",
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_camera_is_named_once() {
        assert_eq!(camera("Canon", "Canon EOS 5D"), "Canon EOS 5D");
        assert_eq!(camera("NIKON CORPORATION", "NIKON D750"), "NIKON D750");
        assert_eq!(camera("Apple", "iPhone 15"), "Apple iPhone 15");
        assert_eq!(camera("", "Pixel 8"), "Pixel 8");
        assert_eq!(camera("Fujifilm", ""), "Fujifilm");
        assert_eq!(camera("", ""), "");
    }

    #[test]
    fn an_exposure_is_written_the_way_cameras_show_it() {
        assert_eq!(
            exposure(Some(0.004), Some(2.8), Some(100), Some(35.)),
            "1/250 s, f/2.8, ISO 100, 35 mm"
        );
        assert_eq!(
            exposure(Some(2.5), Some(8.), None, Some(4.3)),
            "2.5 s, f/8, 4.3 mm"
        );
        assert_eq!(
            exposure(Some(30.), None, Some(3200), None),
            "30 s, ISO 3200"
        );
        assert_eq!(exposure(None, None, None, None), "");
        assert_eq!(exposure(Some(0.), Some(0.), Some(0), Some(0.)), "");
    }

    #[test]
    fn a_place_says_which_half_of_the_world() {
        let madrid = (
            degrees([40., 25., 0.48], "N").unwrap(),
            degrees([3., 42., 13.68], "W").unwrap(),
        );
        assert_eq!(
            place(madrid.0, madrid.1),
            "40.41680\u{b0} N, 3.70380\u{b0} W"
        );
        assert_eq!(
            place(-33.8688, 151.2093),
            "33.86880\u{b0} S, 151.20930\u{b0} E"
        );
        assert_eq!(degrees([f64::NAN, 0., 0.], "N"), None);
        assert_eq!(degrees([400., 0., 0.], "N"), None);
    }

    #[test]
    fn a_time_of_windows_is_a_time() {
        // The first of January 2000 at noon.
        let noon = since_1601(125_912_016_000_000_000).unwrap();
        let seconds = noon
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert_eq!(seconds, 946_728_000);
        assert_eq!(since_1601(5), None);
    }

    #[test]
    fn codecs_get_the_names_people_use() {
        assert_eq!(codec("{34363248-0000-0010-8000-00AA00389B71}"), "H.264");
        assert_eq!(codec("{43564548-0000-0010-8000-00AA00389B71}"), "HEVC");
        assert_eq!(codec("{31637661-0000-0010-8000-00aa00389b71}"), "H.264");
        assert_eq!(codec("{00001610-0000-0010-8000-00AA00389B71}"), "AAC");
        assert_eq!(codec("{00000055-0000-0010-8000-00AA00389B71}"), "MP3");
        assert_eq!(codec("{00000001-0000-0010-8000-00AA00389B71}"), "PCM");
        assert_eq!(
            codec("{E06D802C-DB46-11CF-B4D1-00805F6CBBEA}"),
            "Dolby Digital"
        );
        assert_eq!(codec("{31435641-0000-0010-8000-00AA00389B71}"), "H.264");
        // Four letters with no name here are shown as they are.
        assert_eq!(codec("{5A5A5A5A-0000-0010-8000-00AA00389B71}"), "ZZZZ");
        assert_eq!(codec("{00009999-0000-0010-8000-00AA00389B71}"), "");
        assert_eq!(codec("not a codec"), "");
        assert_eq!(codec(""), "");
    }
}
