//! Small shared pieces of the interface.

use gpui::{
    Div, FontWeight, InteractiveElement, ParentElement, SharedString, Stateful, Styled, Svg, div,
    prelude::FluentBuilder, px, svg,
};

use crate::theme::*;

pub fn icon(path: &'static str, size: f32, color: u32) -> Svg {
    svg()
        .path(path)
        .size(px(size))
        .flex_none()
        .text_color(c(color))
}

/// A horizontal bar filled to `fraction`.
pub fn meter(fraction: f32, width: f32, height: f32, fill: u32, track: u32) -> Div {
    let fraction = fraction.clamp(0., 1.);
    let filled = if fraction > 0. {
        (width * fraction).max(1.)
    } else {
        0.
    };
    div()
        .w(px(width))
        .h(px(height))
        .flex_none()
        .rounded(px(2.))
        .bg(c(track))
        .overflow_hidden()
        .child(div().h_full().w(px(filled)).bg(c(fill)))
}

pub fn keycap(label: &'static str) -> Div {
    div()
        .px(px(4.))
        .h(px(16.))
        .flex()
        .flex_none()
        .items_center()
        .rounded(px(3.))
        .border_1()
        .border_color(c(LINE_2))
        .font_family(MONO_FONT)
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(11.))
        .line_height(px(14.))
        .text_color(c(TEXT_2))
        .child(label)
}

pub fn hint(key: &'static str, label: &'static str) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.))
        .child(keycap(key))
        .child(div().text_color(c(TEXT_3)).child(label))
}

#[derive(Clone, Copy, PartialEq)]
pub enum ButtonKind {
    Plain,
    Primary,
    DangerOutline,
    DangerFill,
}

pub fn button(
    id: &'static str,
    label: impl Into<SharedString>,
    kind: ButtonKind,
    focused: bool,
) -> Stateful<Div> {
    let base = div()
        .id(id)
        .h(px(30.))
        .px(px(12.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .rounded(px(4.))
        .border_1()
        .cursor_pointer()
        .child(label.into());
    let styled = match kind {
        ButtonKind::Plain => base
            .bg(c(RAISED))
            .border_color(c(LINE_2))
            .hover(|style| style.bg(c(RAISED_HOVER))),
        ButtonKind::Primary => base
            .bg(c(BONE))
            .border_color(c(BONE))
            .text_color(c(ON_BONE))
            .font_weight(FontWeight::SEMIBOLD)
            .hover(|style| style.bg(c(BONE_HOVER))),
        ButtonKind::DangerOutline => base
            .border_color(c(DANGER_LINE))
            .text_color(c(DANGER))
            .font_weight(FontWeight::SEMIBOLD)
            .hover(|style| style.bg(c(DANGER_WASH)).border_color(c(DANGER))),
        ButtonKind::DangerFill => base
            .bg(c(DANGER_FILL))
            .border_color(c(DANGER_FILL))
            .text_color(gpui::white())
            .font_weight(FontWeight::SEMIBOLD)
            .hover(|style| style.bg(c(DANGER_FILL_HOVER))),
    };
    styled.when(focused, |button| {
        button.border_2().border_color(c(BONE)).px(px(11.))
    })
}

pub fn icon_button(id: &'static str, icon_path: &'static str, enabled: bool) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(28.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .child(icon(icon_path, 16., if enabled { TEXT_2 } else { TEXT_3 }))
        .when(enabled, |button| {
            button.cursor_pointer().hover(|style| style.bg(c(RAISED)))
        })
        .when(!enabled, |button| button.opacity(0.45))
}

/// A label that is cut with an ellipsis instead of wrapping.
pub fn clipped(text: impl Into<SharedString>) -> Div {
    div()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .child(text.into())
}

/// Text that is being typed, with the caret where the next key goes, or with
/// the part the next key replaces highlighted. When the text is longer than
/// its field, the part before the caret keeps its end in view.
pub fn editing(text: &str, caret: usize, selection: Option<std::ops::Range<usize>>) -> Div {
    if let Some(selection) = selection {
        let piece = |text: &str| {
            div()
                .flex_none()
                .whitespace_nowrap()
                .child(text.to_string())
        };
        return div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .overflow_hidden()
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .justify_end()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .child(piece(&text[..selection.start]))
                            .child(
                                piece(&text[selection.clone()])
                                    .bg(c(SELECT_2))
                                    .text_color(c(TEXT)),
                            )
                            .child(piece(&text[selection.end..])),
                    ),
            );
    }
    let (before, after) = text.split_at(caret.min(text.len()));
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .overflow_hidden()
        .child(
            div()
                .min_w_0()
                .flex()
                .justify_end()
                .overflow_hidden()
                .child(
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .child(before.to_string()),
                ),
        )
        .child(div().w(px(1.)).h(px(16.)).flex_none().bg(c(BONE)))
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .child(after.to_string()),
        )
}

/// Rows of a virtual list shrink to their content unless something
/// full-width holds them.
pub fn list_item(row: impl gpui::IntoElement) -> Div {
    div().w_full().child(row)
}
