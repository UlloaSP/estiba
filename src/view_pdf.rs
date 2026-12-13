//! The pages of a PDF, one under the other in a list that scrolls.

use gpui::{
    AnyElement, Context, IntoElement, ObjectFit, ParentElement, Styled, StyledImage, canvas, div,
    img, list, prelude::FluentBuilder, px,
};

use crate::{
    app::{Estiba, Pdf},
    lang::t,
    theme::*,
};

/// The strip of the background between two pages.
const GAP: f32 = 6.;

impl Estiba {
    /// The area a PDF fills: its pages at the width of the area. Only the
    /// pages in view and their neighbours are drawn, and each holds its
    /// place at its own height before it is.
    pub fn render_pdf_pages(&self, pdf: &Pdf, cx: &mut Context<Self>) -> AnyElement {
        let room = pdf.room.clone();
        let (width, _) = room.get();
        let this = cx.entity();
        div()
            .flex_1()
            .min_h(px(120.))
            .rounded(px(4.))
            .bg(c(CHROME))
            .relative()
            .overflow_hidden()
            .map(|area| {
                if pdf.pages == 0 {
                    area.flex()
                        .items_center()
                        .justify_center()
                        .text_color(c(TEXT_3))
                        .child(t("Loading…"))
                } else if width >= 1. {
                    area.child(
                        list(
                            pdf.scroll.clone(),
                            cx.processor(|this, index: usize, _, _| this.pdf_page(index as u32)),
                        )
                        .size_full(),
                    )
                } else {
                    area
                }
            })
            .child(
                // Comes after the list, so that by now the list has said
                // which pages it shows. Measures the room for the next
                // draw, and starts on the pages that have no picture.
                canvas(
                    move |bounds, window, cx| {
                        let measured =
                            (f32::from(bounds.size.width).floor(), window.scale_factor());
                        if room.replace(measured) != measured {
                            window.request_animation_frame();
                        }
                        this.update(cx, |this, cx| this.draw_pdf_pages(cx));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .into_any_element()
    }

    fn pdf_page(&mut self, index: u32) -> AnyElement {
        let Some(pdf) = &mut self.pdf else {
            return div().into_any_element();
        };
        pdf.want(index);
        let (width, _) = pdf.room.get();
        let last = index + 1 == pdf.pages;
        div()
            .w_full()
            .when(!last, |page| page.pb(px(GAP)))
            .child(
                div()
                    .w(px(width))
                    .h(px(pdf.height_of(index, width)))
                    .bg(c(HOLD))
                    .when_some(pdf.picture_of(index), |page, picture| {
                        page.child(img(picture).size_full().object_fit(ObjectFit::Fill))
                    }),
            )
            .into_any_element()
    }
}
