//! The pages of a text document, one under the other in a list that
//! scrolls, each as wide as the room: white paper of the shape the document
//! gives it, with its words, fills and pictures where `paper` laid them.
//! Nothing of the theme of Estiba is on the paper.
//!
//! Every stretch of words is shaped at its own size and put on its
//! baseline, which is what lets one line mix sizes and families. The fonts
//! are asked here too, for `paper` to break the lines with: how wide a word
//! is from the text system of the window, and how tall a line is from
//! Windows, which counts as Word does.
//!
//! A document is read and laid out on a thread of its own, as far as the
//! view has got and a few pages beyond: `open` starts it, and the list
//! grows at its end as the pages come.

use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

use gpui::{
    AnyElement, AppContext as _, Bounds, Context, Corners, Font, FontFeatures, FontStyle,
    FontWeight, IntoElement, ParentElement, RenderImage, SharedString, Styled, TextAlign, TextRun,
    TextSystem, WindowTextSystem, canvas, div, fill, list, point, prelude::FluentBuilder, px, rgba,
    size,
};
use image::RgbaImage;
use windows::{
    Win32::Graphics::Gdi::{
        CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateFontW, DEFAULT_CHARSET, DEFAULT_QUALITY,
        DeleteDC, DeleteObject, GetTextMetricsW, OUT_DEFAULT_PRECIS, SelectObject, TEXTMETRICW,
    },
    core::PCWSTR,
};

use crate::{
    app::Estiba,
    files::Entry,
    lang::tf,
    office,
    paper::{
        Asked, Face, Feed, First, Kept, Kind, Layout, Look, Mark, Measure, Page, PictureFile,
        Sheets, stand_in,
    },
    preview::DocState,
    slides,
    theme::*,
    view_preview::Around,
};

/// The room kept free beside the pages, above the first and below the last.
const SIDE: f32 = 12.;
const EDGE: f32 = 12.;
/// The strip of the background between two pages.
const GAP: f32 = 12.;
/// The size the fonts are asked at. What they answer is kept as a share of
/// it, which holds at any size.
const ASKED: f32 = 100.;
/// How many pages are laid out before a document is shown: a short one is
/// whole from its first draw.
const FIRST: usize = 8;
/// How many pages beyond the last in view are laid out before the view
/// gets to them.
const AHEAD: usize = 8;

/// Starts on a text document, on a thread of its own that reads it and
/// lays it out as far as the window asks, and waits there for it to ask
/// for more. Comes back when the first pages are done, with the hold the
/// window keeps on the rest: letting go of it ends the thread. `None` for
/// a file that is no such document, or has nothing on it.
pub fn open(
    path: &Path,
    fonts: Arc<TextSystem>,
    stop: &AtomicBool,
) -> Result<Option<Asked>, &'static str> {
    if !office::is_paper(path) {
        return Ok(None);
    }
    let asked = Asked(Arc::new(Feed::default()));
    let (feed, path) = (asked.0.clone(), path.to_path_buf());
    let started = std::thread::Builder::new()
        .name("paper".into())
        .stack_size(4 << 20)
        .spawn(move || {
            // However the thread ends, nobody is left waiting for it.
            struct Ends<'a>(&'a Feed);
            impl Drop for Ends<'_> {
                fn drop(&mut self) {
                    self.0.end();
                }
            }
            let _ends = Ends(&feed);
            // The lines are broken with the fonts of this machine, here
            // and not in the window.
            let mut fonts = Fonts::new(fonts);
            let mut layout = Layout::new(&mut fonts, &feed);
            match office::paper(&path, &feed.stop, &mut |paper| layout.put(paper)) {
                Ok(Some(mut paper)) => layout.end(&mut paper),
                Ok(None) => feed.fail(None),
                Err(reason) => feed.fail(Some(reason)),
            }
        });
    if started.is_err() {
        return Ok(None);
    }
    match asked.0.first(FIRST, stop) {
        First::Pages => Ok(Some(asked)),
        First::Nothing => Ok(None),
        First::Failed(reason) => Err(reason),
        First::Stopped => Err(office::STOPPED),
    }
}

/// How wide and how tall a page is drawn in a room of a width: as wide as
/// the room, and never larger than the paper itself, at 96 to the inch.
pub fn sheet((wide, tall): (f32, f32), across: f32) -> (f32, f32) {
    let (wide, tall) = (wide.max(1.), tall.max(1.));
    let width = (across - 2. * SIDE).min(wide * 96. / 72.).max(48.).floor();
    (width, (width * tall / wide).round().max(1.))
}

/// The page the view is on, from zero: the one at its top, or the next
/// when what is left of that one is less than half of it, or than half of
/// the view where the page is the taller of the two.
pub fn page_on_show(top: usize, into: f32, tall: f32, down: f32, pages: usize) -> usize {
    let next = usize::from(tall - into < tall.min(down) / 2.);
    (top + next).min(pages.saturating_sub(1))
}

fn font_of(family: &str, bold: bool, italic: bool) -> Font {
    Font {
        family: SharedString::from(family.to_string()),
        features: FontFeatures::default(),
        fallbacks: None,
        weight: if bold {
            FontWeight::BOLD
        } else {
            FontWeight::NORMAL
        },
        style: if italic {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        },
    }
}

/// How far the letters of a font go above the baseline and below it, and
/// the room it asks for between two lines, as Windows counts them and Word
/// with it. Shares of the size of the letters.
fn heights(face: &Face) -> Option<[f32; 3]> {
    const EM: i32 = 1000;
    let name: Vec<u16> = face.family.encode_utf16().chain([0]).collect();
    unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return None;
        }
        let font = CreateFontW(
            -EM,
            0,
            0,
            0,
            if face.bold { 700 } else { 400 },
            u32::from(face.italic),
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            DEFAULT_QUALITY,
            0,
            PCWSTR(name.as_ptr()),
        );
        let before = SelectObject(dc, font.into());
        let mut said = TEXTMETRICW::default();
        let known = GetTextMetricsW(dc, &mut said).as_bool();
        SelectObject(dc, before);
        let _ = DeleteObject(font.into());
        let _ = DeleteDC(dc);
        let share = |units: i32| units as f32 / EM as f32;
        (known && said.tmAscent > 0).then(|| {
            [
                share(said.tmAscent),
                share(said.tmDescent),
                share(said.tmExternalLeading),
            ]
        })
    }
}

/// The fonts of this machine, asked for the layout of a document. Made and
/// used on the thread that lays it out.
pub struct Fonts {
    text: WindowTextSystem,
    /// The families this machine has, by their names in small letters.
    here: HashMap<String, Arc<str>>,
    families: HashMap<String, Arc<str>>,
    tall: HashMap<Face, [f32; 3]>,
    wide: HashMap<Face, HashMap<Box<str>, f32>>,
}

impl Fonts {
    pub fn new(text: Arc<TextSystem>) -> Self {
        let here = text
            .all_font_names()
            .into_iter()
            .map(|name| (name.to_lowercase(), Arc::from(name.as_str())))
            .collect();
        Fonts {
            text: WindowTextSystem::new(text),
            here,
            families: HashMap::new(),
            tall: HashMap::new(),
            wide: HashMap::new(),
        }
    }

    fn run(face: &Face, len: usize) -> TextRun {
        TextRun {
            len,
            font: font_of(&face.family, face.bold, face.italic),
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        }
    }
}

impl Measure for Fonts {
    fn family(&mut self, family: &str, kind: Kind) -> Arc<str> {
        let key = family.trim().to_lowercase();
        if let Some(known) = self.families.get(&key) {
            return known.clone();
        }
        let here = &self.here;
        let found = match here.get(&key) {
            Some(own) => own.clone(),
            None => {
                let stands = stand_in(family, kind, &|name| {
                    here.contains_key(&name.to_lowercase())
                });
                here.get(&stands.to_lowercase()).cloned().unwrap_or(stands)
            }
        };
        self.families.insert(key, found.clone());
        found
    }

    fn tall(&mut self, face: &Face) -> [f32; 3] {
        if let Some(known) = self.tall.get(face) {
            return *known;
        }
        let tall = heights(face).unwrap_or_else(|| {
            let line = self
                .text
                .layout_line("x", px(ASKED), &[Self::run(face, 1)], None);
            [
                f32::from(line.ascent) / ASKED,
                f32::from(line.descent) / ASKED,
                0.,
            ]
        });
        self.tall.insert(face.clone(), tall);
        tall
    }

    fn wide(&mut self, face: &Face, text: &str) -> f32 {
        if text.is_empty() {
            return 0.;
        }
        if let Some(known) = self.wide.get(face).and_then(|words| words.get(text)) {
            return *known;
        }
        let line = self
            .text
            .layout_line(text, px(ASKED), &[Self::run(face, text.len())], None);
        let wide = f32::from(line.width) / ASKED;
        self.wide
            .entry(face.clone())
            .or_default()
            .insert(text.into(), wide);
        wide
    }
}

/// The pixels of a picture of a document as the screen takes them, no
/// larger than a page shows them.
pub fn pixels(path: &Path, file: &PictureFile) -> Option<RgbaImage> {
    let (part, bytes) = match &file.kept {
        Kept::Part(part) => (part.clone(), None),
        Kept::Bytes(bytes) => (String::new(), Some(bytes)),
    };
    let as_slide = slides::PictureFile {
        part,
        crop: file.crop,
        share: file.share,
    };
    match bytes {
        Some(bytes) => slides::drawn(bytes, &as_slide),
        None => slides::pixels(path, &as_slide),
    }
}

/// Draws the marks of one page from its top left, `by` times their size.
fn paint_page(
    page: &Page,
    looks: &[Look],
    by: f32,
    bounds: Bounds<gpui::Pixels>,
    pictures: &[(usize, Arc<RenderImage>)],
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) {
    let dot = 1. / window.scale_factor().max(0.5);
    // A line of the paper is drawn on whole dots of the screen, and never
    // thinner than one.
    let snapped = |length: f32| (length * by / dot).round() * dot;
    let at = |x: f32, y: f32| point(bounds.origin.x + px(x * by), bounds.origin.y + px(y * by));
    for mark in page.drawn() {
        match mark {
            Mark::Fill { x, y, w, h, colour } => {
                let thin = *w < 3. || *h < 3.;
                let (left, top, wide, tall) = if thin {
                    (
                        snapped(*x),
                        snapped(*y),
                        snapped(*w).max(dot),
                        snapped(*h).max(dot),
                    )
                } else {
                    (x * by, y * by, w * by, h * by)
                };
                window.paint_quad(fill(
                    Bounds::new(
                        point(bounds.origin.x + px(left), bounds.origin.y + px(top)),
                        size(px(wide), px(tall)),
                    ),
                    rgba(*colour),
                ));
            }
            Mark::Picture { x, y, w, h, file } => {
                let Some((_, picture)) = pictures.iter().find(|(held, _)| held == file) else {
                    continue;
                };
                let place = Bounds::new(at(*x, *y), size(px(w * by), px(h * by)));
                let _ =
                    window.paint_image(place, place, Corners::default(), picture.clone(), 0, false);
            }
            Mark::Text {
                x,
                y,
                size,
                look,
                text,
            } => {
                let Some(Look {
                    family,
                    bold,
                    italic,
                    colour,
                    ..
                }) = looks.get(*look as usize)
                else {
                    continue;
                };
                if text.is_empty() || text.contains('\n') {
                    continue;
                }
                let run = TextRun {
                    len: text.len(),
                    font: font_of(family, *bold, *italic),
                    color: rgba(*colour).into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = window.text_system().shape_line(
                    SharedString::from(text.clone()),
                    px((size * by).max(1.)),
                    &[run],
                    None,
                );
                // The baseline goes where the page has it: a line as tall
                // as its letters starts their ascent above it.
                let above = line.ascent;
                let tall = line.ascent + line.descent;
                let mut origin = at(*x, *y);
                origin.y -= above;
                let _ = line.paint(origin, tall, TextAlign::Left, None, window, cx);
            }
        }
    }
}

impl Estiba {
    /// The document under the cursor, when it shows as pages.
    fn paper_on_show(&self) -> Option<(&crate::preview::Document, &Sheets)> {
        let document = self.previews.document.as_ref()?;
        match &document.state {
            DocState::Paper(sheets) => Some((document, sheets)),
            _ => None,
        }
    }

    /// The pages of a document, each as wide as the room. Only the pages in
    /// view and their neighbours are drawn, and their pictures are decoded
    /// as the view reaches them.
    pub fn render_paper(
        &self,
        around: Around,
        entry: &Entry,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some((document, sheets)) = self
            .paper_on_show()
            .filter(|(document, _)| document.path == entry.path)
        else {
            return around.frame.into_any_element();
        };
        let room = document.room.clone();
        let (across, down) = room.get();
        let pages = sheets.pages.len();
        let top = document.scroll.logical_scroll_top();
        let tall = sheets
            .pages
            .get(top.item_ix)
            .map_or(0., |page| sheet(page.size, across).1);
        let on_show = page_on_show(
            top.item_ix,
            f32::from(top.offset_in_item),
            tall,
            down,
            pages,
        ) + 1;
        // How many pages there are is not known until the last is laid
        // out. Until then the line says how many the file says it had,
        // where that can still be true, or how many there are so far.
        let place = Some(
            match (sheets.whole, sheets.said.filter(|said| *said >= pages)) {
                (Some(true), _) => tf!("Page {} of {}", on_show, pages),
                (Some(false), _) => tf!("Page {} of the first {}", on_show, pages),
                (None, Some(said)) => tf!("Page {} of about {}", on_show, said),
                (None, None) => tf!("Page {} of {} or more", on_show, pages),
            },
        );
        let this = cx.entity();
        around.show(
            place,
            div()
                .flex_1()
                .min_h(px(120.))
                .rounded(px(4.))
                .bg(c(CHROME))
                .relative()
                .overflow_hidden()
                .when(across >= 1. && down >= 1., |area| {
                    area.child(
                        list(
                            document.scroll.clone(),
                            cx.processor(|this, index: usize, _, _| this.paper_sheet(index)),
                        )
                        .size_full(),
                    )
                })
                .child(
                    // Comes after the list. Measures the room for the next
                    // draw, and once the pages in view are painted and have
                    // said which pictures they miss, starts on those, and
                    // asks for the pages the view is getting near.
                    canvas(
                        move |bounds, window, _| {
                            let measured = (
                                f32::from(bounds.size.width).floor(),
                                f32::from(bounds.size.height).floor(),
                            );
                            if room.replace(measured) != measured {
                                window.request_animation_frame();
                            }
                        },
                        move |_, _, window, cx| {
                            if this.update(cx, |this, cx| this.paper_painted(cx)) {
                                window.request_animation_frame();
                            }
                        },
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                ),
        )
    }

    fn paper_sheet(&mut self, index: usize) -> AnyElement {
        let Some((document, sheets)) = self.paper_on_show() else {
            return div().into_any_element();
        };
        let (across, _) = document.room.get();
        let Some(page) = sheets.pages.get(index).cloned() else {
            return div().into_any_element();
        };
        let looks = sheets.looks.clone();
        let (width, height) = sheet(page.size, across);
        let by = width / page.size.0.max(1.);
        // The last page there is so far has the room under it of the last
        // of all, so that the end of the list does not move when it is.
        let last = index + 1 == sheets.pages.len();
        let asked: Vec<usize> = page.pictures().collect();
        let pictures: Vec<(usize, Arc<RenderImage>)> = asked
            .iter()
            .filter_map(|file| Some((*file, sheets.picture(*file)?)))
            .collect();
        let wanted = sheets.wanted.clone();
        div()
            .w_full()
            .flex()
            .justify_center()
            .pt(px(if index == 0 { EDGE } else { GAP / 2. }))
            .pb(px(if last { EDGE } else { GAP / 2. }))
            // The line around a page is Estiba's: it tells the paper from
            // the room where the two are of one colour.
            .child(
                div()
                    .flex_none()
                    .border_1()
                    .border_color(c(LINE))
                    // Paper is white in every theme.
                    .bg(rgba(slides::WHITE))
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, cx| {
                                // Only a page that is painted is in view.
                                wanted.borrow_mut().extend(&asked);
                                window.with_content_mask(
                                    Some(gpui::ContentMask { bounds }),
                                    |window| {
                                        paint_page(
                                            &page, &looks, by, bounds, &pictures, window, cx,
                                        );
                                    },
                                );
                            },
                        )
                        .w(px(width))
                        .h(px(height)),
                    ),
            )
            .into_any_element()
    }

    /// What follows the painting of the pages in view: the pages after
    /// them are asked for, and their pictures. Says whether the view moved,
    /// which asks for another draw.
    fn paper_painted(&mut self, cx: &mut Context<Self>) -> bool {
        let moved = self.want_paper(cx);
        self.load_paper_pictures(cx);
        moved
    }

    /// Asks for the pages the view is near the end of, a few ahead of it,
    /// and looks out for them until they come. Where the view was sent
    /// beyond the pages there were, it goes on as far as those there are
    /// now let it. Says whether it did.
    fn want_paper(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(document) = &mut self.previews.document else {
            return false;
        };
        let DocState::Paper(sheets) = &mut document.state else {
            return false;
        };
        let scroll = &document.scroll;
        let mut moved = false;
        if sheets.owed > 0. {
            let left = f32::from(
                scroll.max_offset_for_scrollbar().y + scroll.scroll_px_offset_for_scrollbar().y,
            );
            let paid = sheets.owed.min(left.max(0.));
            if paid >= 1. {
                scroll.scroll_by(px(paid));
                moved = true;
            }
            sheets.owed -= paid;
            if sheets.whole.is_some() || sheets.owed < 1. {
                sheets.owed = 0.;
            }
        }
        if sheets.whole.is_some() {
            return moved;
        }
        let (across, down) = document.room.get();
        let top = scroll.logical_scroll_top();
        // The last page in view, and how far below the view the pages
        // there are reach.
        let mut last = top.item_ix;
        let mut reach = -f32::from(top.offset_in_item) - down - sheets.owed;
        let mut tall = 1056.;
        while let Some(page) = sheets.pages.get(last) {
            tall = sheet(page.size, across).1 + GAP;
            reach += tall;
            if reach >= 0. {
                break;
            }
            last += 1;
        }
        let beyond = ((-reach).max(0.) / tall).ceil() as usize;
        sheets.want(last + 1 + beyond + AHEAD);
        if sheets.waiting() && !sheets.watching {
            sheets.watching = true;
            let stop = document.stop.clone();
            // The pages come from another thread, which is asked every
            // few moments for as long as some are owed.
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(25))
                        .await;
                    let waiting = this.update(cx, |this, cx| this.gain_paper(&stop, cx));
                    if !waiting.unwrap_or(false) {
                        break;
                    }
                }
            })
            .detach();
        }
        moved
    }

    /// Takes the pages that were laid out since the last look, and makes
    /// the list as long as they are. Says whether more are waited for.
    fn gain_paper(&mut self, stop: &Arc<AtomicBool>, cx: &mut Context<Self>) -> bool {
        let Some(document) = &mut self.previews.document else {
            return false;
        };
        // The cursor may be on another file by now.
        if !Arc::ptr_eq(&document.stop, stop) {
            return false;
        }
        let DocState::Paper(sheets) = &mut document.state else {
            return false;
        };
        if let Some(added) = sheets.gain() {
            let had = sheets.pages.len() - added;
            if added > 0 {
                // The list grows at its end and stays where it is. The
                // page that was the last is measured again with the new:
                // it gives up the room it had under it.
                document.scroll.splice(had..had, added);
                document
                    .scroll
                    .remeasure_items(had.saturating_sub(1)..had + added);
            }
            cx.notify();
        }
        sheets.watching = sheets.waiting();
        sheets.watching
    }

    /// Decodes the next picture the pages in view are waiting for, in the
    /// background, one at a time. Called when the pages have been painted,
    /// and again when a picture is done.
    pub fn load_paper_pictures(&mut self, cx: &mut Context<Self>) {
        let Some(document) = &mut self.previews.document else {
            return;
        };
        let DocState::Paper(sheets) = &mut document.state else {
            return;
        };
        if sheets.loading {
            return;
        }
        let Some(index) = sheets.next() else {
            return;
        };
        sheets.loading = true;
        let (path, stop, files) = (
            document.path.clone(),
            document.stop.clone(),
            sheets.files.clone(),
        );
        cx.spawn(async move |this, cx| {
            let picture = cx
                .background_spawn(async move {
                    let pixels = pixels(&path, files.get(index)?)?;
                    Some(Arc::new(RenderImage::new([image::Frame::new(pixels)])))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                // The cursor may be on another file by now.
                match &mut this.previews.document {
                    Some(document) if Arc::ptr_eq(&document.stop, &stop) => {
                        if let DocState::Paper(sheets) = &mut document.state {
                            sheets.loading = false;
                            this.old_pictures.extend(sheets.take(index, picture));
                        }
                    }
                    _ => this.old_pictures.extend(picture),
                }
                this.load_paper_pictures(cx);
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_as_wide_as_the_room_whatever_its_shape() {
        assert_eq!(sheet((612., 792.), 636.), (612., 792.));
        assert_eq!(sheet((612., 792.), 330.), (306., 396.));
        assert_eq!(sheet((612., 792.), 2000.), (816., 1056.));
        // On its side, and before the room is measured.
        assert_eq!(sheet((792., 612.), 420.), (396., 306.));
        assert_eq!(sheet((612., 792.), 0.).0, 48.);
    }

    #[test]
    fn the_page_on_show_is_the_one_most_of_the_view_starts_with() {
        assert_eq!(page_on_show(0, 0., 792., 900., 12), 0);
        assert_eq!(page_on_show(3, 300., 792., 900., 12), 3);
        assert_eq!(page_on_show(3, 500., 792., 900., 12), 4);
        // A page taller than the view stays until little of it is left.
        assert_eq!(page_on_show(3, 500., 792., 400., 12), 3);
        assert_eq!(page_on_show(3, 700., 792., 400., 12), 4);
        assert_eq!(page_on_show(11, 700., 792., 900., 12), 11);
        assert_eq!(page_on_show(0, 0., 792., 900., 0), 0);
    }
}
