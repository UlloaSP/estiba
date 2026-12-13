//! Copies and moves: the one the status bar shows, the list of all of them,
//! and the question about names that are taken.

use std::sync::atomic::Ordering;

use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Stateful, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
    relative,
};

use crate::{
    app::{CLASH_ANSWERS, Estiba, Job},
    cleanup::name_of,
    files::format_size,
    lang::{en, t, tf, tn},
    ops,
    theme::*,
    ui::{ButtonKind, button, clipped, icon, keycap, meter},
};

/// How many copies the list shows at once.
const JOBS_SHOWN: usize = 6;

/// "Copying 3 items" or "Moving 1 item".
fn what(job: &Job) -> String {
    job.kind.doing(job.count as u64)
}

/// How far a copy has got, from 0 to 1, and the same in words.
fn progress(job: &Job) -> (f32, Option<String>) {
    let done = job.progress.done.load(Ordering::Relaxed);
    let total = job.progress.total.load(Ordering::Relaxed);
    if total > 0 {
        (
            done as f32 / total as f32,
            Some(tf!("{} of {}", format_size(done), format_size(total))),
        )
    } else {
        (0., None)
    }
}

fn small_button(id: (&'static str, usize), icon_path: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .size(scaled(18.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(3.))
        .cursor_pointer()
        .hover(|style| style.bg(c(RAISED)))
        .child(icon(icon_path, 12., TEXT_2))
}

impl Estiba {
    fn pause_button(
        &self,
        id: &'static str,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let paused = self.jobs.get(index).is_some_and(|job| job.paused);
        small_button(
            (id, index),
            if paused {
                "icons/play.svg"
            } else {
                "icons/pause.svg"
            },
        )
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.pause_job(index, cx);
            cx.notify();
        }))
    }

    fn cancel_button(
        &self,
        id: &'static str,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        small_button((id, index), "icons/x.svg").on_click(cx.listener(
            move |this, _: &ClickEvent, _, cx| {
                this.cancel_job(index, cx);
                cx.notify();
            },
        ))
    }

    /// The copy that has its turn, in the status bar: how far it is, a way
    /// to pause it and to stop it, and how many more there are. A click on
    /// the words opens the list.
    pub fn render_job_status(&self, index: usize, cx: &mut Context<Self>) -> Div {
        let job = &self.jobs[index];
        let (fraction, amount) = progress(job);
        let mut line = match (job.paused, amount) {
            (true, Some(amount)) => tf!("Paused: {}", amount),
            (true, None) => tf!("Paused: {}", what(job).to_lowercase()),
            (false, Some(amount)) => format!("{}: {amount}", what(job)),
            (false, None) => format!("{}\u{2026}", what(job)),
        };
        let others = self.jobs.len() - 1;
        if others > 0 {
            line.push_str(". ");
            line.push_str(&tf!("{} more in the list.", others));
        }
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(meter(
                fraction,
                120.,
                4.,
                if job.paused { TEXT_3 } else { BONE },
                METER_TRACK,
            ))
            .child(
                div()
                    .id("job-status")
                    .min_w_0()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.toggle_queue_panel();
                        cx.notify();
                    }))
                    .child(clipped(line).text_color(c(TEXT))),
            )
            .child(self.pause_button("status-pause", index, cx))
            .child(self.cancel_button("status-cancel", index, cx))
    }

    /// Every copy and move that is running or waiting, above the status
    /// bar. Opened with Ctrl+J or from the status bar.
    pub fn render_queue(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(cursor) = self.queue_panel else {
            return div().into_any_element();
        };
        let runner = self.running_job();
        let first = cursor
            .saturating_sub(JOBS_SHOWN - 1)
            .min(self.jobs.len().saturating_sub(JOBS_SHOWN));
        let rows = self
            .jobs
            .iter()
            .enumerate()
            .skip(first)
            .take(JOBS_SHOWN)
            .map(|(index, job)| {
                let (fraction, amount) = progress(job);
                let state = if job.paused {
                    t("Paused").to_string()
                } else if Some(index) != runner {
                    t("Waiting").to_string()
                } else {
                    amount.unwrap_or_else(|| t("Starting").to_string())
                };
                div()
                    .id(("job", index))
                    .cursor_pointer()
                    .p(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(c(if index == cursor { BONE } else { DECK }))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.queue_panel = Some(index);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                clipped(tf!("{} to {}", what(job), name_of(&job.folder))).flex_1(),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(scaled(12.))
                                    .text_color(c(TEXT_2))
                                    .child(state),
                            )
                            .child(self.pause_button("job-pause", index, cx))
                            .child(self.cancel_button("job-cancel", index, cx)),
                    )
                    .child(
                        div()
                            .h(px(4.))
                            .w_full()
                            .rounded(px(2.))
                            .bg(c(METER_TRACK))
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(fraction.clamp(0., 1.)))
                                    .bg(c(if job.paused { TEXT_3 } else { BONE })),
                            ),
                    )
            })
            .collect::<Vec<_>>();
        let hidden = self.jobs.len().saturating_sub(JOBS_SHOWN);
        let key = |key: &'static str, label: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .child(keycap(key))
                .child(label)
        };

        div()
            .id("queue-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.queue_panel = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("queue-panel")
                    .occlude()
                    .absolute()
                    .bottom(px(status_h() + 6.))
                    .left(px(8.))
                    .w(scaled(440.))
                    .p(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .rounded(px(6.))
                    .bg(c(DECK))
                    .border_1()
                    .border_color(c(LINE_2))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px(px(8.))
                            .pt(px(4.))
                            .pb(px(6.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t("Copies and moves")),
                    )
                    .when(self.jobs.is_empty(), |panel| {
                        panel.child(
                            div()
                                .px(px(8.))
                                .pb(px(8.))
                                .text_color(c(TEXT_2))
                                .child(t("Nothing is being copied or moved.")),
                        )
                    })
                    .children(rows)
                    .when(hidden > 0, |panel| {
                        panel.child(
                            div()
                                .px(px(8.))
                                .text_size(scaled(12.))
                                .text_color(c(TEXT_3))
                                .child(tf!(
                                    "{} of {} shown",
                                    JOBS_SHOWN.min(self.jobs.len()),
                                    self.jobs.len()
                                )),
                        )
                    })
                    .when(!self.jobs.is_empty(), |panel| {
                        panel.child(
                            div()
                                .px(px(8.))
                                .pt(px(8.))
                                .pb(px(4.))
                                .flex()
                                .gap(px(14.))
                                .text_size(scaled(12.))
                                .text_color(c(TEXT_2))
                                .child(key("Space", t("Pause or go on")))
                                .child(key("Del", t("Stop")))
                                .child(key("Esc", t("Close"))),
                        )
                    }),
            )
            .into_any_element()
    }

    /// Asks what to do with names that are taken where a copy or a move is
    /// going. Keeping both has the focus when it opens.
    pub fn render_clash(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(ask) = &self.clash else {
            return div().into_any_element();
        };
        let taken = ask.taken.len();
        let names = ask.taken.iter().take(5).map(|path| {
            clipped(name_of(path))
                .font_family(MONO_FONT)
                .text_size(scaled(12.))
                .line_height(scaled(18.))
                .text_color(c(TEXT_2))
        });
        let others = ask.count.saturating_sub(taken);
        const LABELS: [(&str, &str); 4] = [
            ("clash-cancel", en!("Cancel")),
            ("clash-skip", en!("Skip")),
            ("clash-replace", en!("Replace")),
            ("clash-keep", en!("Keep both")),
        ];
        let buttons = LABELS.iter().enumerate().map(|(index, &(id, label))| {
            let kind = if CLASH_ANSWERS[index] == Some(ops::Clash::KeepBoth) {
                ButtonKind::Primary
            } else {
                ButtonKind::Plain
            };
            button(id, t(label), kind, ask.focused == index).on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    this.answer_clash(index, cx);
                    cx.notify();
                },
            ))
        });

        div()
            .id("clash-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(scrim())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.answer_clash(0, cx);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("clash")
                    .occlude()
                    .w(scaled(520.))
                    .p(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .rounded(px(6.))
                    .bg(c(DECK))
                    .border_1()
                    .border_color(c(LINE_2))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        clipped(tn!(
                            taken as u64,
                            "{} name is taken in {}",
                            "{} names are taken in {}",
                            name_of(&ask.folder)
                        ))
                        .text_size(scaled(17.))
                        .line_height(scaled(22.))
                        .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(div().text_color(c(TEXT_2)).child(match ask.kind {
                        ops::Kind::Move => {
                            t("Keep both gives what you move a number. Replace sends what is there to the Recycle Bin. Skip leaves both where they are.")
                        }
                        ops::Kind::Copy => {
                            t("Keep both gives the copy a number. Replace sends what is there to the Recycle Bin. Skip copies nothing over it.")
                        }
                        ops::Kind::Compress => {
                            t("Keep both gives the new zip a number. Replace sends what is there to the Recycle Bin. Skip makes no zip.")
                        }
                        ops::Kind::Extract => {
                            t("Keep both gives what comes out a number. Replace sends what is there to the Recycle Bin. Skip leaves it in the archive.")
                        }
                    }))
                    .child(
                        div()
                            .p(px(10.))
                            .flex()
                            .flex_col()
                            .rounded(px(4.))
                            .bg(c(CHROME))
                            .children(names)
                            .when(taken > 5, |list| {
                                list.child(
                                    div()
                                        .text_size(scaled(12.))
                                        .text_color(c(TEXT_3))
                                        .child(tf!("and {} more", taken - 5)),
                                )
                            }),
                    )
                    .when(others > 0, |dialog| {
                        dialog.child(
                            div()
                                .text_size(scaled(12.))
                                .line_height(scaled(16.))
                                .text_color(c(TEXT_3))
                                .child(match ask.kind {
                                    ops::Kind::Move => tn!(
                                        others,
                                        "The other {} is moved either way.",
                                        "The other {} are moved either way."
                                    ),
                                    ops::Kind::Extract => tn!(
                                        others,
                                        "The other {} is extracted either way.",
                                        "The other {} are extracted either way."
                                    ),
                                    _ => tn!(
                                        others,
                                        "The other {} is copied either way.",
                                        "The other {} are copied either way."
                                    ),
                                }),
                        )
                    })
                    .child(
                        div()
                            .pt(px(4.))
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .children(buttons),
                    ),
            )
            .into_any_element()
    }
}
