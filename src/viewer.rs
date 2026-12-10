//! The picture that fills the window: which one, how it is turned and how
//! close, the slideshow, and the reading of the file.
//!
//! The viewer has no list of its own. It shows what the cursor of the tab is
//! on, and going to the next picture moves that cursor, so marking, deleting
//! and copying act on the picture in view.

use std::{
    fs::File,
    io::BufReader,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{AppContext as _, Context, RenderImage, SMOOTH_SVG_SCALE_FACTOR, SvgRenderer, Window};
use image::{
    AnimationDecoder, DynamicImage, Frame, ImageDecoder, ImageFormat, ImageReader, Limits,
    RgbaImage, codecs::gif::GifDecoder, imageops, metadata::Orientation,
};
use smallvec::SmallVec;

use crate::{
    app::{Estiba, Mode, is_previewable_image},
    theme::{STATUS_H, TITLE_BAR_H, VIEWER_BAR_H},
};

/// How long the slideshow stays on a picture.
const SLIDE: Duration = Duration::from_secs(4);
const ZOOM_STEP: f32 = 1.25;
const CLOSEST: f32 = 32.;
const FARTHEST: f32 = 0.02;
/// How far an arrow key moves a picture that is larger than the window.
const PAN_STEP: f32 = 96.;
/// A picture with a longer side is made smaller before it is drawn: a
/// graphics card takes no texture much larger than this.
const LONGEST_SIDE: u32 = 8192;
/// The most the frames of an animation may take in memory. One that needs
/// more shows its first frame.
const ANIMATION_BYTES: usize = 256 << 20;

/// A picture as it is on screen.
pub struct Shown {
    pub path: PathBuf,
    turns: u8,
    pub picture: Arc<RenderImage>,
    /// Width and height at 100%, after turning.
    pub size: (f32, f32),
    /// Whether `size` is in pixels of the file, as for a photo, or in the
    /// units of the window, as for a drawing.
    in_pixels: bool,
}

pub struct Viewer {
    /// The folder it was opened in. It closes when the tab leaves it.
    dir: PathBuf,
    pub path: PathBuf,
    /// Quarter turns to the right. Only the view is turned, not the file.
    turns: u8,
    /// One is a pixel of the picture on a pixel of the screen. `None` fits
    /// the picture to the window, without enlarging it.
    pub zoom: Option<f32>,
    /// How far the middle of the picture is from the middle of the window.
    pan: (f32, f32),
    pub shown: Option<Shown>,
    pub failed: Option<&'static str>,
    /// The file being read. One at a time: a held key must not start a
    /// reading for every picture it passes.
    reading: Option<(PathBuf, u8)>,
    pub playing: bool,
    /// When the picture in view came up, for the slideshow.
    since: Instant,
    show: u64,
    /// The room for the picture and the scale of the window, as of the last
    /// frame.
    area: (f32, f32),
    scale: f32,
    /// Where a drag began, and the pan at that moment.
    grab: Option<((f32, f32), (f32, f32))>,
}

/// Where a picture goes in its area.
#[derive(Debug, PartialEq)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub zoom: f32,
    pan: (f32, f32),
}

/// `natural` is the size at 100% in the units of the window. A picture never
/// leaves the area: one that is smaller stays in the middle, and one that is
/// larger stops with its edge at the edge.
pub fn place(area: (f32, f32), natural: (f32, f32), zoom: Option<f32>, pan: (f32, f32)) -> Place {
    let fit = (area.0 / natural.0).min(area.1 / natural.1).min(1.);
    let zoom = zoom.unwrap_or(fit).clamp(FARTHEST, CLOSEST);
    let (width, height) = (natural.0 * zoom, natural.1 * zoom);
    let held = |pan: f32, side: f32, room: f32| {
        let slack = ((side - room) / 2.).max(0.);
        pan.clamp(-slack, slack)
    };
    let pan = (held(pan.0, width, area.0), held(pan.1, height, area.1));
    Place {
        x: (area.0 - width) / 2. + pan.0,
        y: (area.1 - height) / 2. + pan.1,
        width,
        height,
        zoom,
        pan,
    }
}

impl Viewer {
    fn new(dir: PathBuf, path: PathBuf) -> Self {
        Viewer {
            dir,
            path,
            turns: 0,
            zoom: None,
            pan: (0., 0.),
            shown: None,
            failed: None,
            reading: None,
            playing: false,
            since: Instant::now(),
            show: 0,
            area: (1., 1.),
            scale: 1.,
            grab: None,
        }
    }

    /// The picture to draw. While it is being turned, the one before stays;
    /// while another file is being read, nothing does, so that no picture
    /// is on screen under the name of another.
    pub fn picture(&self) -> Option<&Shown> {
        self.shown
            .as_ref()
            .filter(|shown| shown.path == self.path && self.failed.is_none())
    }

    /// Where the picture in view goes, when there is one.
    pub fn place(&self) -> Option<Place> {
        let shown = self.picture()?;
        let natural = if shown.in_pixels {
            (shown.size.0 / self.scale, shown.size.1 / self.scale)
        } else {
            shown.size
        };
        Some(place(self.area, natural, self.zoom, self.pan))
    }

    /// The size of the file's picture in pixels, for a photo.
    pub fn pixels(&self) -> Option<(u32, u32)> {
        let shown = self.shown.as_ref().filter(|shown| shown.in_pixels)?;
        // While the next picture is being read, the one before is still on
        // screen under the new name. Its size is not the new one's.
        self.is_current()
            .then_some((shown.size.0 as u32, shown.size.1 as u32))
    }

    /// Whether the picture in view is the one asked for, turned as asked.
    pub fn is_current(&self) -> bool {
        self.shown
            .as_ref()
            .is_some_and(|shown| shown.path == self.path && shown.turns == self.turns)
    }

    fn fits(&self) -> bool {
        self.place().is_none_or(|place| {
            place.width <= self.area.0 + 0.5 && place.height <= self.area.1 + 0.5
        })
    }

    /// Goes to `zoom`, keeping the point `about` of the area where it is.
    /// The point is counted from the middle.
    fn zoom_to(&mut self, zoom: f32, about: (f32, f32)) {
        let Some(now) = self.place() else {
            return;
        };
        let zoom = zoom.clamp(FARTHEST, CLOSEST);
        let by = zoom / now.zoom;
        self.pan = (
            about.0 - (about.0 - now.pan.0) * by,
            about.1 - (about.1 - now.pan.1) * by,
        );
        self.zoom = Some(zoom);
    }

    fn fit(&mut self) {
        self.zoom = None;
        self.pan = (0., 0.);
    }

    fn pan_by(&mut self, x: f32, y: f32) {
        if let Some(now) = self.place() {
            self.pan = (now.pan.0 + x, now.pan.1 + y);
        }
    }
}

impl Estiba {
    /// Opens the picture under the cursor over the whole window.
    pub fn open_viewer(&mut self) {
        let tab = self.tab();
        if let Some(entry) = tab.current()
            && !entry.is_dir
            && is_previewable_image(&entry.name)
        {
            let viewer = Viewer::new(tab.dir.clone(), entry.path.clone());
            self.menu = None;
            self.viewer = Some(viewer);
        }
    }

    pub fn close_viewer(&mut self) {
        if let Some(viewer) = self.viewer.take() {
            self.old_pictures
                .extend(viewer.shown.map(|shown| shown.picture));
        }
    }

    /// The places in the list of the pictures of the folder, in its order
    /// and through its filter.
    fn viewer_pictures(&self) -> Vec<usize> {
        let tab = self.tab();
        tab.view
            .iter()
            .enumerate()
            .filter(|&(_, &index)| {
                let entry = &tab.entries[index];
                !entry.is_dir && is_previewable_image(&entry.name)
            })
            .map(|(place, _)| place)
            .collect()
    }

    /// Which of the folder's pictures is in view, from one, and how many
    /// there are.
    pub fn viewer_count(&self) -> (usize, usize) {
        let pictures = self.viewer_pictures();
        let cursor = self.tab().cursor;
        let at = pictures.iter().position(|&place| place == cursor);
        (at.map_or(0, |at| at + 1), pictures.len())
    }

    /// Goes `by` pictures on. The slideshow goes round; the keys stop at
    /// the ends.
    fn viewer_step(&mut self, by: isize, round: bool) {
        let pictures = self.viewer_pictures();
        let cursor = self.tab().cursor;
        let Some(at) = pictures.iter().position(|&place| place == cursor) else {
            return;
        };
        let count = pictures.len() as isize;
        let to = at as isize + by;
        let to = if round {
            to.rem_euclid(count)
        } else {
            to.clamp(0, count - 1)
        };
        self.set_cursor(pictures[to as usize]);
    }

    /// Follows the cursor, reads the picture it is on, and closes when there
    /// is no picture left to show. Called on every frame.
    pub fn sync_viewer(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(viewer) = &self.viewer else {
            return;
        };
        if self.mode != Mode::Browse || self.tab().dir != viewer.dir {
            self.close_viewer();
            return;
        }
        // The cursor leaves a picture when it is deleted or filtered out:
        // the next one takes its place, or the one before at the end.
        let pictures = self.viewer_pictures();
        let cursor = self.tab().cursor;
        if !pictures.contains(&cursor) {
            let near = pictures
                .iter()
                .find(|&&place| place > cursor)
                .or(pictures.last());
            match near {
                Some(&place) => self.set_cursor(place),
                None => {
                    self.close_viewer();
                    return;
                }
            }
        }
        let Some(path) = self.tab().current().map(|entry| entry.path.clone()) else {
            self.close_viewer();
            return;
        };
        let viewport = window.viewport_size();
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        viewer.scale = window.scale_factor();
        viewer.area = (
            f32::from(viewport.width).max(1.),
            (f32::from(viewport.height) - TITLE_BAR_H - VIEWER_BAR_H - STATUS_H).max(1.),
        );
        if viewer.path != path {
            viewer.path = path;
            viewer.turns = 0;
            viewer.failed = None;
            viewer.fit();
        }
        if viewer.is_current() || viewer.failed.is_some() || viewer.reading.is_some() {
            return;
        }
        let wanted = (viewer.path.clone(), viewer.turns);
        viewer.reading = Some(wanted.clone());
        let drawings = cx.svg_renderer();
        cx.spawn(async move |this, cx| {
            let (path, turns) = wanted.clone();
            let read = cx
                .background_spawn(async move { read(&path, turns, &drawings) })
                .await;
            let _ = this.update(cx, |this, cx| {
                cx.notify();
                let Some(viewer) = &mut this.viewer else {
                    this.old_pictures
                        .extend(read.ok().map(|shown| shown.picture));
                    return;
                };
                viewer.reading = None;
                // The cursor may have moved on while this was read. The next
                // frame asks for the picture it is on now.
                if (viewer.path.clone(), viewer.turns) != wanted {
                    this.old_pictures
                        .extend(read.ok().map(|shown| shown.picture));
                    return;
                }
                match read {
                    Ok(shown) => {
                        let old = viewer.shown.replace(shown);
                        viewer.since = Instant::now();
                        this.old_pictures.extend(old.map(|shown| shown.picture));
                    }
                    Err(reason) => viewer.failed = Some(reason),
                }
            });
        })
        .detach();
    }

    pub fn viewer_key(&mut self, key: &str, shift: bool, cx: &mut Context<Self>) {
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        let fits = viewer.fits();
        let zoom = viewer.place().map_or(1., |place| place.zoom);
        match key {
            "escape" | "f" => self.close_viewer(),
            "pagedown" => self.viewer_step(1, false),
            "pageup" => self.viewer_step(-1, false),
            "home" => self.viewer_step(isize::MIN / 2, false),
            "end" => self.viewer_step(isize::MAX / 2, false),
            // The arrows move a picture that is larger than the window, and
            // go from picture to picture when all of it is in view.
            "right" | "l" if fits => self.viewer_step(1, false),
            "left" | "h" if fits => self.viewer_step(-1, false),
            "right" | "l" => viewer.pan_by(-PAN_STEP, 0.),
            "left" | "h" => viewer.pan_by(PAN_STEP, 0.),
            "down" | "j" => viewer.pan_by(0., -PAN_STEP),
            "up" | "k" => viewer.pan_by(0., PAN_STEP),
            "+" | "=" => viewer.zoom_to(zoom * ZOOM_STEP, (0., 0.)),
            "-" => viewer.zoom_to(zoom / ZOOM_STEP, (0., 0.)),
            "0" => viewer.fit(),
            "1" => viewer.zoom_to(1., (0., 0.)),
            "r" => self.turn_viewer(if shift { 3 } else { 1 }),
            "p" => self.toggle_slideshow(cx),
            "enter" => self.open_current(cx),
            "m" => self.mark_viewed(cx),
            "delete" => {
                if let Some(entry) = self.tab().current().cloned() {
                    if shift {
                        self.ask_permanent_delete(vec![entry.path], entry.size);
                    } else {
                        self.delete(vec![entry.path], false, cx);
                    }
                }
            }
            _ => {}
        }
    }

    pub fn viewer_step_by(&mut self, by: isize) {
        self.viewer_step(by, false);
    }

    /// Turns the view a quarter to the right, `quarters` times.
    pub fn turn_viewer(&mut self, quarters: u8) {
        if let Some(viewer) = &mut self.viewer {
            viewer.turns = (viewer.turns + quarters) % 4;
            viewer.failed = None;
            viewer.fit();
        }
    }

    /// Zooms one step in or out about the middle, as the buttons do.
    pub fn zoom_viewer(&mut self, closer: bool) {
        if let Some(viewer) = &mut self.viewer
            && let Some(place) = viewer.place()
        {
            let by = if closer { ZOOM_STEP } else { 1. / ZOOM_STEP };
            viewer.zoom_to(place.zoom * by, (0., 0.));
        }
    }

    /// The whole picture, or its real size when it is already whole.
    pub fn fit_viewer(&mut self, real_size: bool) {
        if let Some(viewer) = &mut self.viewer {
            if real_size {
                viewer.zoom_to(1., (0., 0.));
            } else {
                viewer.fit();
            }
        }
    }

    /// A point of the window as the area counts it: from its middle.
    fn in_viewer_area(&self, x: f32, y: f32) -> (f32, f32) {
        let area = self.viewer.as_ref().map_or((0., 0.), |viewer| viewer.area);
        (
            x - area.0 / 2.,
            y - TITLE_BAR_H - VIEWER_BAR_H - area.1 / 2.,
        )
    }

    /// The wheel zooms about the pointer. `lines` is positive away from the
    /// user.
    pub fn wheel_viewer(&mut self, lines: f32, x: f32, y: f32) {
        let about = self.in_viewer_area(x, y);
        if let Some(viewer) = &mut self.viewer
            && let Some(place) = viewer.place()
        {
            // A notch of the wheel is three lines, and one step of the keys.
            let steps = (lines / 3.).clamp(-3., 3.);
            viewer.zoom_to(place.zoom * ZOOM_STEP.powf(steps), about);
        }
    }

    /// A press on the picture takes hold of it. A second press in a row goes
    /// between the whole picture and its real size, about the pointer.
    pub fn press_viewer(&mut self, x: f32, y: f32, twice: bool) {
        let about = self.in_viewer_area(x, y);
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        if twice {
            if viewer.zoom.is_some() {
                viewer.fit();
            } else {
                viewer.zoom_to(1., about);
            }
            viewer.grab = None;
        } else if let Some(place) = viewer.place() {
            viewer.grab = Some(((x, y), place.pan));
        }
    }

    pub fn drag_viewer(&mut self, x: f32, y: f32, held: bool) {
        if let Some(viewer) = &mut self.viewer {
            match viewer.grab {
                Some((from, pan)) if held => {
                    viewer.pan = (pan.0 + x - from.0, pan.1 + y - from.1);
                }
                _ => viewer.grab = None,
            }
        }
    }

    pub fn mark_viewed(&mut self, cx: &mut Context<Self>) {
        if let Some(entry) = self.tab().current().cloned() {
            self.toggle_marks(vec![entry], cx);
        }
    }

    /// Starts or stops going to the next picture every few seconds, and
    /// round to the first after the last.
    pub fn toggle_slideshow(&mut self, cx: &mut Context<Self>) {
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        viewer.playing = !viewer.playing;
        viewer.show += 1;
        if !viewer.playing {
            return;
        }
        viewer.since = Instant::now();
        let show = viewer.show;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let on = this.update(cx, |this, cx| {
                    let Some(viewer) = &this.viewer else {
                        return false;
                    };
                    if !viewer.playing || viewer.show != show {
                        return false;
                    }
                    // A picture gets its time from when it came up, however
                    // long it took to read. One that cannot be read gets the
                    // same time for its message.
                    let settled = viewer.is_current() || viewer.failed.is_some();
                    if settled && viewer.since.elapsed() >= SLIDE {
                        this.viewer_step(1, true);
                        if let Some(viewer) = &mut this.viewer {
                            viewer.since = Instant::now();
                        }
                        cx.notify();
                    }
                    true
                });
                if !on.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }
}

const UNREADABLE: &str = "This image could not be read.";
const UNDECODABLE: &str = "This image could not be decoded.";

fn read(path: &Path, turns: u8, drawings: &SvgRenderer) -> Result<Shown, &'static str> {
    let is_drawing = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("svg"));
    let (picture, size, in_pixels) = if is_drawing {
        let bytes = std::fs::read(path).map_err(|_| UNREADABLE)?;
        // GPUI makes a drawing into pixels at twice its size, so it stays
        // sharp up to 200%.
        let drawn = drawings
            .render_single_frame(&bytes, 1.)
            .map_err(|_| UNDECODABLE)?;
        let pixels = drawn.size(0);
        let (width, height) = (pixels.width.0 as u32, pixels.height.0 as u32);
        let size = (
            width as f32 / SMOOTH_SVG_SCALE_FACTOR,
            height as f32 / SMOOTH_SVG_SCALE_FACTOR,
        );
        if turns == 0 {
            (drawn, size, false)
        } else {
            // Already in the order the screen takes, so only turned.
            let bytes = drawn.as_bytes(0).ok_or(UNDECODABLE)?.to_vec();
            let pixels = RgbaImage::from_raw(width, height, bytes).ok_or(UNDECODABLE)?;
            let frame = Frame::new(turned(pixels, turns));
            (Arc::new(RenderImage::new([frame])), size, false)
        }
    } else {
        let (frames, size) = read_pixels(path, turns)?;
        let size = (size.0 as f32, size.1 as f32);
        (Arc::new(RenderImage::new(frames)), size, true)
    };
    let size = if turns % 2 == 1 {
        (size.1, size.0)
    } else {
        size
    };
    Ok(Shown {
        path: path.to_path_buf(),
        turns,
        picture,
        size,
        in_pixels,
    })
}

/// The frames of a photo or an animation, turned, in the order of colours
/// the screen takes, and the size of the picture in the file.
fn read_pixels(path: &Path, turns: u8) -> Result<(SmallVec<[Frame; 1]>, (u32, u32)), &'static str> {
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

fn turned(pixels: RgbaImage, turns: u8) -> RgbaImage {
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
    fn a_picture_is_fitted_without_being_enlarged() {
        // Larger than the area: made to fit, in the middle.
        let fitted = place((800., 600.), (1600., 600.), None, (0., 0.));
        assert_eq!(
            (fitted.zoom, fitted.width, fitted.height),
            (0.5, 800., 300.)
        );
        assert_eq!((fitted.x, fitted.y), (0., 150.));
        // Smaller: left at its size.
        let small = place((800., 600.), (100., 50.), None, (0., 0.));
        assert_eq!((small.zoom, small.x, small.y), (1., 350., 275.));
    }

    #[test]
    fn a_picture_cannot_be_moved_out_of_the_window() {
        // Twice as wide as the area: it moves until its edge is at the edge.
        let far = place((800., 600.), (800., 300.), Some(2.), (5000., 5000.));
        assert_eq!((far.x, far.y), (0., 0.));
        assert_eq!(far.pan, (400., 0.));
        let other = place((800., 600.), (800., 300.), Some(2.), (-5000., 0.));
        assert_eq!(other.x, -800.);
    }

    #[test]
    fn zooming_keeps_the_point_under_the_pointer() {
        let mut viewer = Viewer::new(PathBuf::new(), PathBuf::new());
        viewer.area = (800., 600.);
        viewer.shown = Some(Shown {
            path: PathBuf::new(),
            turns: 0,
            picture: Arc::new(RenderImage::new([Frame::new(RgbaImage::new(1, 1))])),
            size: (1600., 1200.),
            in_pixels: true,
        });
        // The point 200 right of the middle shows the picture's pixel 1200
        // when the picture is fitted at 50%.
        let about = (200., 0.);
        let before = viewer.place().unwrap();
        let pixel = (400. + about.0 - before.x) / before.zoom;
        viewer.zoom_to(2., about);
        let after = viewer.place().unwrap();
        assert_eq!((400. + about.0 - after.x) / after.zoom, pixel);
    }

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
}
