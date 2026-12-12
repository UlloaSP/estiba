//! Drawing the picture that fills the window, and the row of controls above
//! it.

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, ParentElement, ScrollEvent,
    SharedString, Stateful, StatefulInteractiveElement, Styled, StyledImage, div, img,
    prelude::FluentBuilder, px,
};

use crate::{
    app::Estiba,
    lang::{t, tc, tf},
    theme::*,
    ui::{clipped, icon, icon_button},
};

/// A control with a word on it, the height of the ones with an icon.
fn word_button(id: &'static str, label: &'static str, on: bool) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .h(scaled(28.))
        .px(px(8.))
        .flex()
        .flex_none()
        .items_center()
        .rounded(px(4.))
        .cursor_pointer()
        .text_size(scaled(12.))
        .text_color(c(if on { TEXT } else { TEXT_2 }))
        .when(on, |button| button.bg(c(RAISED)))
        .hover(|style| style.bg(c(RAISED)))
        .child(label)
}

fn divider() -> gpui::Div {
    div()
        .w(px(1.))
        .h(scaled(16.))
        .mx(px(4.))
        .flex_none()
        .bg(c(LINE_2))
}

impl Estiba {
    pub fn render_viewer(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(viewer) = &self.viewer else {
            return div().into_any_element();
        };
        let name: SharedString = self
            .tab()
            .current()
            .map(|entry| entry.name.clone())
            .unwrap_or_default();
        let (at, count) = self.viewer_count();
        let place = viewer.place();
        let zoom = match &place {
            Some(place) if viewer.is_current() => format!("{:.0}%", place.zoom * 100.),
            _ => String::new(),
        };

        let act = |id: &'static str,
                   glyph: &'static str,
                   enabled: bool,
                   run: fn(&mut Estiba, &mut Context<Estiba>)| {
            icon_button(id, glyph, enabled).when(enabled, |button| {
                button.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    run(this, cx);
                    cx.notify();
                }))
            })
        };
        let word = |id: &'static str,
                    label: &'static str,
                    on: bool,
                    run: fn(&mut Estiba, &mut Context<Estiba>)| {
            word_button(id, label, on).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                run(this, cx);
                cx.notify();
            }))
        };

        let bar = div()
            .h(px(viewer_bar_h()))
            .px(px(12.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .bg(c(DECK))
            .border_b_1()
            .border_color(c(LINE))
            .child(icon("icons/file-image.svg", 16., Category::Images.color()))
            .child(
                clipped(name)
                    .ml(px(6.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(TEXT)),
            )
            .child(
                div()
                    .ml(px(10.))
                    .flex_none()
                    .text_size(scaled(12.))
                    .text_color(c(TEXT_2))
                    .child(tf!("{} of {}", at, count)),
            )
            .when(self.is_marked(&viewer.path), |bar| {
                bar.child(
                    div()
                        .ml(px(10.))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(4.))
                        .text_size(scaled(12.))
                        .text_color(c(DANGER))
                        .child(icon("icons/trash-2.svg", 12., DANGER))
                        .child(tc!("Marked", "one picture")),
                )
            })
            .child(div().flex_1().min_w(px(8.)))
            .child(act(
                "viewer-previous",
                "icons/arrow-left.svg",
                at > 1,
                |this, _| this.viewer_step_by(-1),
            ))
            .child(act(
                "viewer-next",
                "icons/arrow-right.svg",
                at < count,
                |this, _| this.viewer_step_by(1),
            ))
            .child(divider())
            .child(act(
                "viewer-out",
                "icons/minus.svg",
                place.is_some(),
                |this, _| this.zoom_viewer(false),
            ))
            .child(
                div()
                    .w(scaled(44.))
                    .flex_none()
                    .text_size(scaled(12.))
                    .text_color(c(TEXT_2))
                    .text_center()
                    .child(zoom),
            )
            .child(act(
                "viewer-in",
                "icons/plus.svg",
                place.is_some(),
                |this, _| this.zoom_viewer(true),
            ))
            .child(word(
                "viewer-fit",
                t("Fit"),
                viewer.zoom.is_none(),
                |this, _| this.fit_viewer(false),
            ))
            .child(word(
                "viewer-real",
                "1:1",
                viewer.zoom.is_some_and(|zoom| zoom == 1.),
                |this, _| this.fit_viewer(true),
            ))
            .child(divider())
            .child(act(
                "viewer-left",
                "icons/rotate-ccw.svg",
                true,
                |this, _| this.turn_viewer(3),
            ))
            .child(act(
                "viewer-right",
                "icons/rotate-cw.svg",
                true,
                |this, _| this.turn_viewer(1),
            ))
            .child(divider())
            .child(act(
                "viewer-show",
                if viewer.playing {
                    "icons/pause.svg"
                } else {
                    "icons/play.svg"
                },
                count > 1,
                |this, cx| this.toggle_slideshow(cx),
            ))
            .child(divider())
            .child(act("viewer-close", "icons/x.svg", true, |this, _| {
                this.close_viewer()
            }));

        let note = |text: &'static str| {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(c(TEXT_3))
                .child(text)
        };
        let area = div()
            .id("viewer-area")
            .flex_1()
            .min_h_0()
            .w_full()
            .relative()
            .overflow_hidden()
            .bg(c(CHROME))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                let lines = f32::from(event.delta.pixel_delta(px(20.)).y) / 20.;
                this.wheel_viewer(lines, event.position.x.into(), event.position.y.into());
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.press_viewer(
                        event.position.x.into(),
                        event.position.y.into(),
                        event.click_count == 2,
                    );
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.drag_viewer(
                    event.position.x.into(),
                    event.position.y.into(),
                    event.pressed_button == Some(MouseButton::Left),
                );
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.drag_viewer(0., 0., false);
                    cx.notify();
                }),
            )
            .map(|area| match (viewer.picture(), place, viewer.failed) {
                // What cannot be shown says so instead of leaving the last
                // picture under another name.
                (_, _, Some(reason)) => area.child(note(reason)),
                (Some(shown), Some(place), _) => area.child(
                    // An animation only runs in a picture that has a name.
                    img(shown.picture.clone())
                        .id("viewer-picture")
                        .absolute()
                        .left(px(place.x))
                        .top(px(place.y))
                        .w(px(place.width))
                        .h(px(place.height))
                        .object_fit(ObjectFit::Fill),
                ),
                _ => area,
            });

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(bar)
            .child(area)
            .into_any_element()
    }
}
