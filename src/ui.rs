//! Small shared pieces of the interface.

use gpui::{
    AnyView, App, AppContext as _, Context, Div, FontWeight, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, Render, SharedString, Stateful, Styled, Svg,
    Window, div, prelude::FluentBuilder, px, svg,
};

use crate::theme::*;

pub fn icon(path: &'static str, size: f32, color: u32) -> Svg {
    svg()
        .path(path)
        .size(scaled(size))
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

pub fn keycap(label: impl Into<SharedString>) -> Div {
    div()
        .px(px(4.))
        .h(scaled(16.))
        .flex()
        .flex_none()
        .items_center()
        .rounded(px(3.))
        .border_1()
        .border_color(c(LINE_2))
        .font_family(MONO_FONT)
        .font_weight(FontWeight::MEDIUM)
        .text_size(scaled(11.))
        .line_height(scaled(14.))
        .text_color(c(TEXT_2))
        .child(label.into())
}

/// A key and what it does. A command the user left without a key has only
/// what it does.
pub fn hint(key: impl Into<SharedString>, label: impl Into<SharedString>) -> Div {
    let key = key.into();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.))
        .when(!key.is_empty(), |hint| hint.child(keycap(key)))
        .child(div().text_color(c(TEXT_3)).child(label.into()))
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
        .h(scaled(30.))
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
            .text_color(c(ON_DANGER))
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
        .size(scaled(28.))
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

/// A small button of the head of a preview or of a list: an icon alone, on
/// a darker square when what it switches is on.
pub fn tool_button(id: &'static str, icon_path: &'static str, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .size(scaled(24.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .cursor_pointer()
        .when(on, |button| button.bg(c(RAISED)))
        .hover(|style| style.bg(c(RAISED)))
        .child(icon(icon_path, 14., if on { TEXT } else { TEXT_2 }))
}

struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(4.))
            .bg(c(DECK))
            .border_1()
            .border_color(c(LINE_2))
            .font_family(UI_FONT)
            .text_size(scaled(12.))
            .line_height(scaled(16.))
            .text_color(c(TEXT))
            .child(self.0.clone())
    }
}

/// What a button with only an icon says when the pointer rests on it: what
/// it does, and its key when it has one.
pub fn tip(
    text: impl Into<SharedString>,
    key: Option<String>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text: SharedString = match key {
        Some(key) => format!("{} ({key})", text.into()).into(),
        None => text.into(),
    };
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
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
        .child(div().w(px(1.)).h(scaled(16.)).flex_none().bg(c(BONE)))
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

/// How wide a picker is with text at 100 %.
pub const PICKER_W: f32 = 560.;

/// How many rows of a picker show before it scrolls.
pub const PICKER_ROWS: usize = 12;

/// How many rows of a list that opens under the toolbar show before it
/// scrolls: `most`, or as many as a short window has room for above the
/// status bar. The smallest window has room for fifteen at 100 %.
pub fn rows_shown(window_height: f32, most: usize) -> usize {
    // The field, the line under it and the room around the list.
    let around = 62. * text_scale() + 32.;
    let room = window_height - title_bar_h() - toolbar_h() - status_h() - around;
    ((room / row_h()) as usize).clamp(3, most)
}

/// A list that opens over the window, centred under the toolbar, with a
/// field at its top that narrows it. `nothing` is the line it shows under the
/// field: that no row answers what was typed, or what the list has to say.
/// A press outside it calls `close`.
pub fn picker(
    id: &'static str,
    window_width: f32,
    query: &str,
    hint: impl Into<SharedString>,
    nothing: Option<SharedString>,
    rows: impl IntoElement,
    close: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let field = div()
        .h(scaled(30.))
        .mb(px(6.))
        .px(px(8.))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .rounded(px(4.))
        .bg(c(HOLD))
        .border_1()
        .border_color(c(BONE))
        .child(icon("icons/search.svg", 14., TEXT_3))
        .child(if query.is_empty() {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .child(div().w(px(1.)).h(scaled(16.)).flex_none().bg(c(BONE)))
                .child(clipped(hint).text_color(c(TEXT_3)))
        } else {
            editing(query, query.len(), None)
        });
    let width = (PICKER_W * text_scale()).min(window_width - 16.);
    div()
        .id(id)
        .occlude()
        .absolute()
        .inset_0()
        .on_mouse_down(MouseButton::Left, close)
        .child(
            div()
                .id((id, 1usize))
                .occlude()
                .absolute()
                .top(px(title_bar_h() + toolbar_h() + 8.))
                .left(px(((window_width - width) / 2.).max(8.)))
                .w(px(width))
                .p(px(8.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .rounded(px(6.))
                .bg(c(DECK))
                .border_1()
                .border_color(c(LINE_2))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(field)
                .when_some(nothing, |panel, nothing| {
                    panel.child(
                        div()
                            .px(px(8.))
                            .pb(px(4.))
                            .text_color(c(TEXT_3))
                            .child(nothing),
                    )
                })
                .child(rows),
        )
}
