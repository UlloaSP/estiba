//! The slides of a presentation, one under the other in a list that
//! scrolls. Each is a card of the shape of the slide with its shapes where
//! the file has them, in the colours and the sizes of the file: nothing of
//! the theme of Estiba is inside a slide. A slide that is not read yet is
//! its card, white: the list says at each draw which slides are in view,
//! and a thread of the presentation's own reads those and the ones around
//! them.

use std::{
    path::Path,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

use gpui::{
    AnyElement, AppContext as _, Context, Div, Font, FontFeatures, FontStyle, FontWeight,
    IntoElement, ListOffset, ObjectFit, ParentElement, RenderImage, SharedString,
    StrikethroughStyle, Styled, StyledImage, StyledText, TextRun, UnderlineStyle, canvas, div, img,
    linear_color_stop, linear_gradient, list, prelude::FluentBuilder, px, rgba,
};

use crate::{
    app::Estiba,
    feed::{Ends, First},
    files::Entry,
    lang::tf,
    office,
    preview::DocState,
    slides::{
        self, Align, Anchor, Asked, Fill, Inside, Paragraph, Round, Shape, Show, Table, Text,
    },
    theme::*,
    view_preview::Around,
};

/// Starts on a presentation, on a thread of its own that reads the slides
/// the window has in view and those around them, and waits there for the
/// view to move. Comes back when the first slides are read, with the hold
/// the window keeps on the rest: letting go of it ends the thread. `None`
/// for a file that is no presentation.
pub fn open(path: &Path, stop: &AtomicBool) -> Result<Option<Asked>, &'static str> {
    if !office::is_deck(path) {
        return Ok(None);
    }
    let asked = Asked::default();
    let (feed, path) = (asked.0.clone(), path.to_path_buf());
    let started = std::thread::Builder::new()
        .name("slides".into())
        .stack_size(4 << 20)
        .spawn(move || {
            let _ends = Ends(&*feed);
            if office::deck(&path, &mut |reader| slides::serve(reader, &feed)).is_none() {
                feed.fail(None);
            }
        });
    if started.is_err() {
        return Ok(None);
    }
    match asked.0.first(stop) {
        First::Ready => Ok(Some(asked)),
        First::Nothing => Ok(None),
        First::Failed(reason) => Err(reason),
        First::Stopped => Err(office::STOPPED),
    }
}

/// The room kept free beside the slides, above the first and below the last.
const SIDE: f32 = 16.;
const EDGE: f32 = 12.;
/// The strip of the background between two slides.
const GAP: f32 = 12.;

/// How wide and how tall a slide is drawn in a room: as wide as the room
/// lets it, and no taller than the room, so that a slide is seen whole.
pub fn card((wide, tall): (f32, f32), (across, down): (f32, f32)) -> (f32, f32) {
    let (wide, tall) = (wide.max(1.), tall.max(1.));
    let width = (across - 2. * SIDE)
        .min((down - 2. * EDGE) * wide / tall)
        .max(48.)
        .floor();
    (width, (width * tall / wide).round().max(1.))
}

/// The slide the view is on, from zero: the one at its top, or the next
/// when less than half of that one is left in view.
pub fn slide_on_show(top: usize, into: f32, tall: f32, slides: usize) -> usize {
    let next = usize::from(into > (tall + GAP) / 2.);
    (top + next).min(slides.saturating_sub(1))
}

fn fill(element: Div, fill: &Fill, radius: f32, show: &Show) -> Div {
    match fill {
        Fill::None => element,
        Fill::Solid(colour) => element.bg(rgba(*colour)),
        // Their angle is from left to right, and that of the window from
        // the bottom up.
        Fill::Blend(from, to, angle) => element.bg(linear_gradient(
            angle + 90.,
            linear_color_stop(rgba(*from), 0.),
            linear_color_stop(rgba(*to), 1.),
        )),
        Fill::Picture(index) => element.when_some(show.picture(*index), |element, picture| {
            element.child(
                img(picture)
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .rounded(px(radius))
                    .object_fit(ObjectFit::Fill),
            )
        }),
    }
}

fn paragraph(paragraph: &Paragraph, by: f32) -> Div {
    let size = (paragraph.drawn_size() * by).max(1.);
    let line = if paragraph.fixed {
        paragraph.leading * by
    } else {
        paragraph.leading * size
    }
    .max(1.);
    let mut text = String::new();
    let mut runs = Vec::new();
    for run in paragraph.runs.iter().filter(|run| !run.text.is_empty()) {
        text.push_str(&run.text);
        let thickness = px((size / 14.).max(1.));
        runs.push(TextRun {
            len: run.text.len(),
            font: Font {
                family: match &run.family {
                    Some(family) => SharedString::new(&**family),
                    None => UI_FONT.into(),
                },
                features: FontFeatures::default(),
                fallbacks: None,
                weight: if run.bold {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                },
                style: if run.italic {
                    FontStyle::Italic
                } else {
                    FontStyle::Normal
                },
            },
            color: rgba(run.colour).into(),
            background_color: None,
            underline: run.underline.then_some(UnderlineStyle {
                thickness,
                color: None,
                wavy: false,
            }),
            strikethrough: run.struck.then_some(StrikethroughStyle {
                thickness,
                color: None,
            }),
        });
    }
    let before = (paragraph.left - paragraph.hang).max(0.) * by;
    div()
        .w_full()
        .flex()
        .flex_none()
        .min_h(px(line))
        .pt(px(paragraph.before * by))
        .pb(px(paragraph.after * by))
        .text_size(px(size))
        .line_height(px(line))
        .when(before > 0., |row| {
            row.child(div().w(px(before)).flex_none())
        })
        .when_some(paragraph.bullet.as_ref(), |row, bullet| {
            row.child(
                div()
                    .flex_none()
                    .map(|sign| {
                        if paragraph.hang > 0. {
                            sign.w(px(paragraph.hang * by))
                        } else {
                            sign.pr(px(size * 0.4))
                        }
                    })
                    .text_size(px((size * bullet.scale).max(1.)))
                    .text_color(rgba(bullet.colour))
                    .child(SharedString::new(bullet.text.as_str())),
            )
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .map(|words| match paragraph.align {
                    Align::Left => words,
                    Align::Centre => words.text_center(),
                    Align::Right => words.text_right(),
                })
                .when(!text.is_empty(), |words| {
                    words.child(StyledText::new(text).with_runs(runs))
                }),
        )
}

/// The paragraphs of a shape or of a cell, in the room its insets leave.
fn text(text: &Text, by: f32) -> Div {
    let [left, top, right, bottom] = text.insets.map(|inset| px(inset * by));
    div()
        .flex()
        .flex_col()
        .pl(left)
        .pt(top)
        .pr(right)
        .pb(bottom)
        .map(|column| match text.anchor {
            Anchor::Top => column.justify_start(),
            Anchor::Middle => column.justify_center(),
            Anchor::Bottom => column.justify_end(),
        })
        .when(!text.wraps, |column| column.whitespace_nowrap())
        .children(text.paragraphs.iter().map(|one| paragraph(one, by)))
}

fn table(table: &Table, by: f32) -> Div {
    let line = table.line.map(rgba);
    div()
        .flex()
        .flex_col()
        .when_some(line, |grid, line| {
            grid.border_t_1().border_l_1().border_color(line)
        })
        .children(table.rows.iter().map(|row| {
            let mut column = 0;
            div()
                .flex()
                .flex_none()
                .min_h(px(row.height * by))
                .children(row.cells.iter().map(|cell| {
                    let wide: f32 = table.columns.iter().skip(column).take(cell.span).sum();
                    column += cell.span;
                    div()
                        .w(px(wide * by))
                        .flex_none()
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .when_some(cell.fill, |cell, colour| cell.bg(rgba(colour)))
                        .when_some(line, |cell, line| {
                            cell.border_r_1().border_b_1().border_color(line)
                        })
                        .child(text(&cell.text, by).flex_1())
                }))
        }))
}

fn shape(shape: &Shape, by: f32, show: &Show) -> Div {
    let frame = &shape.frame;
    let radius = match shape.round {
        Round::Square => 0.,
        Round::By(radius) => radius * by,
        Round::Full => frame.w.max(frame.h) * by,
    };
    let placed = div()
        .absolute()
        .left(px(frame.x * by))
        .top(px(frame.y * by))
        .w(px(frame.w * by))
        .h(px(frame.h * by))
        .rounded(px(radius));
    let placed =
        fill(placed, &shape.fill, radius, show).when_some(shape.line, |placed, (colour, width)| {
            placed
                .border(px((width * by).max(1.)))
                .border_color(rgba(colour))
        });
    match &shape.inside {
        Inside::Nothing => placed,
        Inside::Text(words) => placed.child(text(words, by).size_full()),
        Inside::Table(cells) => placed.child(table(cells, by)),
    }
}

impl Estiba {
    /// The presentation under the cursor, when it shows as slides.
    fn deck_on_show(&self) -> Option<(&crate::preview::Document, &Show)> {
        let document = self.previews.document.as_ref()?;
        match &document.state {
            DocState::Deck(show) => Some((document, show)),
            _ => None,
        }
    }

    /// The slides of a presentation, each as wide as the room lets it.
    /// Only the slides in view and their neighbours are drawn. They are
    /// read, and their pictures decoded, as the view reaches them.
    pub fn render_slides(
        &self,
        around: Around,
        entry: &Entry,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some((document, show)) = self
            .deck_on_show()
            .filter(|(document, _)| document.path == entry.path)
        else {
            return around.frame.into_any_element();
        };
        let room = document.room.clone();
        let (across, down) = room.get();
        let slides = show.count();
        let top = document.scroll.logical_scroll_top();
        let (_, tall) = card(show.size, (across, down));
        let on_show = slide_on_show(top.item_ix, f32::from(top.offset_in_item), tall, slides) + 1;
        // A file whose slides are not parts of their own is looked through
        // for them while its first ones show.
        let place = match show.whole {
            Some(true) => (slides > 1).then(|| tf!("Slide {} of {}", on_show, slides)),
            Some(false) => Some(tf!("Slide {} of the first {}", on_show, slides)),
            None => Some(tf!("Slide {} of {} or more", on_show, slides)),
        };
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
                            cx.processor(|this, index: usize, _, _| this.slide_card(index)),
                        )
                        .size_full(),
                    )
                })
                .child(
                    // Comes after the list, so that by now the list has
                    // said which slides it shows. Measures the room for the
                    // next draw, asks for the slides in view that are not
                    // read, and starts on the pictures that are missing.
                    canvas(
                        move |bounds, window, cx| {
                            let measured = (
                                f32::from(bounds.size.width).floor(),
                                f32::from(bounds.size.height).floor(),
                            );
                            if room.replace(measured) != measured {
                                window.request_animation_frame();
                            }
                            this.update(cx, |this, cx| {
                                this.want_slides(cx);
                                this.load_slide_pictures(cx);
                            });
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                ),
        )
    }

    fn slide_card(&mut self, index: usize) -> AnyElement {
        let Some(document) = &mut self.previews.document else {
            return div().into_any_element();
        };
        let room = document.room.get();
        let DocState::Deck(show) = &mut document.state else {
            return div().into_any_element();
        };
        show.want(index);
        let show = &*show;
        let (width, height) = card(show.size, room);
        let by = width / show.size.0.max(1.);
        let last = index + 1 == show.count();
        let sheet = div()
            .w(px(width))
            .h(px(height))
            .flex_none()
            .relative()
            .overflow_hidden()
            // The paper, which a slide and a picture that are still being
            // read leave in view.
            .bg(rgba(slides::WHITE))
            .font_family(UI_FONT)
            .font_weight(FontWeight::NORMAL)
            .text_color(rgba(slides::BLACK));
        let sheet = match show.slide(index) {
            Some(slide) => fill(sheet, &slide.ground, 0., show)
                .children(slide.shapes.iter().map(|one| shape(one, by, show))),
            None => sheet,
        };
        div()
            .w_full()
            .flex()
            .justify_center()
            .pt(px(if index == 0 { EDGE } else { GAP / 2. }))
            .pb(px(if last { EDGE } else { GAP / 2. }))
            // The line around a slide is Estiba's: it tells a slide from
            // the room where the two are of one colour.
            .child(
                div()
                    .flex_none()
                    .border_1()
                    .border_color(c(LINE))
                    .child(sheet),
            )
            .into_any_element()
    }

    /// Tells the reader of the presentation which slides are in view, and
    /// looks out for the ones it has to read until they come.
    fn want_slides(&mut self, cx: &mut Context<Self>) {
        let Some(document) = &mut self.previews.document else {
            return;
        };
        let DocState::Deck(show) = &mut document.state else {
            return;
        };
        let room = document.room.get();
        let top = document.scroll.logical_scroll_top();
        let (_, tall) = card(show.size, room);
        let reach = f32::from(top.offset_in_item) + room.1;
        let in_view = (reach / (tall + GAP)).ceil().max(1.) as usize;
        show.look((top.item_ix, top.item_ix + in_view - 1));
        if show.waiting() && !show.watching {
            show.watching = true;
            let stop = document.stop.clone();
            // The slides come from another thread, which is asked every
            // few moments for as long as some are owed.
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(25))
                        .await;
                    let waiting = this.update(cx, |this, cx| this.gain_slides(&stop, cx));
                    if !waiting.unwrap_or(false) {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    /// Takes the slides that were read since the last look, and makes the
    /// list as long as the slides that were found. Says whether more are
    /// waited for.
    fn gain_slides(&mut self, stop: &Arc<AtomicBool>, cx: &mut Context<Self>) -> bool {
        let Some(document) = &mut self.previews.document else {
            return false;
        };
        // The cursor may be on another file by now.
        if !Arc::ptr_eq(&document.stop, stop) {
            return false;
        }
        let DocState::Deck(show) = &mut document.state else {
            return false;
        };
        if let Some(added) = show.gain() {
            let had = show.count() - added;
            if added > 0 {
                // The list grows at its end and stays where it is. The
                // slide that was the last is measured again: it gives up
                // the room it had under it.
                document.scroll.splice(had..had, added);
                document
                    .scroll
                    .remeasure_items(had.saturating_sub(1)..had + added);
            }
            // The view was sent to the end of the slides there were, or
            // beyond it.
            if let Some(goal) = show.goal {
                let last = show.count().saturating_sub(1);
                if added > 0 {
                    document.scroll.scroll_to(ListOffset {
                        item_ix: goal.min(last),
                        offset_in_item: px(0.),
                    });
                }
                if show.whole.is_some() || goal < last {
                    show.goal = None;
                }
            }
            cx.notify();
        }
        show.watching = show.waiting();
        show.watching
    }

    /// Decodes the next picture the slides in view are waiting for, in the
    /// background, one at a time. Called when the list has said which
    /// slides it shows, and again when a picture is done.
    pub fn load_slide_pictures(&mut self, cx: &mut Context<Self>) {
        let Some(document) = &mut self.previews.document else {
            return;
        };
        let DocState::Deck(show) = &mut document.state else {
            return;
        };
        if show.loading {
            return;
        }
        let Some(index) = show.next() else {
            return;
        };
        let Some(file) = show.file(index).cloned() else {
            return;
        };
        show.loading = true;
        let (path, stop, share) = (document.path.clone(), document.stop.clone(), file.share);
        cx.spawn(async move |this, cx| {
            let picture = cx
                .background_spawn(async move {
                    let pixels = slides::pixels(&path, &file)?;
                    Some(Arc::new(RenderImage::new([image::Frame::new(pixels)])))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                // The cursor may be on another file by now.
                match &mut this.previews.document {
                    Some(document) if Arc::ptr_eq(&document.stop, &stop) => {
                        if let DocState::Deck(show) = &mut document.state {
                            show.loading = false;
                            this.old_pictures.extend(show.take(index, share, picture));
                        }
                    }
                    _ => this.old_pictures.extend(picture),
                }
                this.load_slide_pictures(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Goes `by` slides forward in the presentation on show, or back. Going
    /// back from the middle of a slide goes to its top first. A slide need
    /// not be read to be gone to: it is when the view is on it.
    pub fn turn_slide(&mut self, by: i32) {
        let Some(document) = &mut self.previews.document else {
            return;
        };
        let DocState::Deck(show) = &mut document.state else {
            return;
        };
        let slides = show.count();
        if slides == 0 {
            return;
        }
        let top = document.scroll.logical_scroll_top();
        let into = f32::from(top.offset_in_item);
        let (_, tall) = card(show.size, document.room.get());
        let on_show = slide_on_show(top.item_ix, into, tall, slides);
        let back_to_its_top = by < 0 && on_show == top.item_ix && into > EDGE + 1.;
        // At the end of the slides found so far in a file that is still
        // looked through, the view cannot say how far it was sent: the last
        // slide of a list never reaches the top.
        let from = show.goal.filter(|_| by > 0).unwrap_or(on_show);
        let asked = if back_to_its_top {
            on_show.saturating_add_signed(by as isize + 1)
        } else {
            from.saturating_add_signed(by as isize)
        };
        let to = asked.min(slides - 1);
        // The view goes on to it as the slides are found.
        show.goal = (by > 0 && show.whole.is_none() && asked >= slides - 1).then_some(asked);
        document.scroll.scroll_to(ListOffset {
            item_ix: to,
            offset_in_item: px(0.),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slide_is_as_wide_as_the_room_and_no_taller() {
        // A narrow room: the width decides.
        assert_eq!(card((960., 540.), (432., 900.)), (400., 225.));
        // A wide one: the slide is seen whole.
        assert_eq!(card((960., 540.), (1600., 564.)), (960., 540.));
        assert_eq!(card((720., 540.), (1600., 564.)), (720., 540.));
        // Before the room is measured, and for a slide with no size.
        assert_eq!(card((960., 540.), (0., 0.)).0, 48.);
        assert_eq!(card((0., 0.), (432., 300.)), (276., 276.));
    }

    #[test]
    fn the_slide_on_show_is_the_one_most_of_the_view_starts_with() {
        assert_eq!(slide_on_show(0, 0., 225., 12), 0);
        assert_eq!(slide_on_show(3, 100., 225., 12), 3);
        assert_eq!(slide_on_show(3, 130., 225., 12), 4);
        // At the end of the list the last slide never reaches the top.
        assert_eq!(slide_on_show(10, 500., 540., 12), 11);
        assert_eq!(slide_on_show(11, 500., 540., 12), 11);
        assert_eq!(slide_on_show(0, 0., 225., 0), 0);
    }
}
