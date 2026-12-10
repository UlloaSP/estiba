//! The tabs as they are, written down while Estiba runs, so that the next
//! start opens them again.

use std::{path::PathBuf, time::Duration};

use gpui::{AppContext as _, Context};

use crate::{
    app::{Estiba, UpdateState},
    settings::Session,
};

/// The folders of the tabs and of the panes beside them with their side,
/// the tab in front, and the folders that were open lately. A change in any
/// of these is worth writing down.
type Shape = (Vec<(PathBuf, Option<(PathBuf, bool)>)>, usize, Vec<PathBuf>);

#[derive(Default)]
pub struct Kept {
    written: Option<Shape>,
    /// A write is waiting for the tabs to settle.
    waiting: bool,
}

const SETTLE: Duration = Duration::from_millis(400);

impl Estiba {
    /// The tabs to open again. The deletion list goes along only across a
    /// restart for an update: marks from another day would be a surprise.
    pub fn session(&self, with_marks: bool) -> Session {
        Session {
            tabs: self.tabs.iter().map(|tab| tab.dir.clone()).collect(),
            active: self.active,
            marks: if with_marks {
                self.marks.iter().map(|mark| mark.path.clone()).collect()
            } else {
                Vec::new()
            },
            cursors: self.tabs.iter().map(|tab| tab.cursor_path()).collect(),
            beside: self
                .tabs
                .iter()
                .map(|tab| tab.other.as_ref().map(|other| other.dir.clone()))
                .collect(),
            beside_on_left: self.tabs.iter().map(|tab| tab.other_on_left).collect(),
            recent: self.recent.clone(),
        }
    }

    fn session_shape(&self) -> Shape {
        let tabs = self
            .tabs
            .iter()
            .map(|tab| {
                let beside = tab
                    .other
                    .as_ref()
                    .map(|other| (other.dir.clone(), tab.other_on_left));
                (tab.dir.clone(), beside)
            })
            .collect();
        (tabs, self.active, self.recent.clone())
    }

    /// A restart for an update has written the session itself, with the
    /// marks, and nothing may write over it.
    fn session_is_handed_over(&self) -> bool {
        matches!(self.updates.state, UpdateState::Restarting)
    }

    /// Run before every frame: writes the tabs down a moment after they
    /// changed, in the background.
    pub fn sync_session(&mut self, cx: &mut Context<Self>) {
        if self.session.waiting || self.session.written.as_ref() == Some(&self.session_shape()) {
            return;
        }
        self.session.waiting = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let Ok(Some(session)) = this.update(cx, |this, _| {
                this.session.waiting = false;
                if this.session_is_handed_over() {
                    return None;
                }
                this.session.written = Some(this.session_shape());
                Some(this.session(false))
            }) else {
                return;
            };
            cx.background_spawn(async move {
                let _ = session.save();
            })
            .await;
        })
        .detach();
    }

    /// Writes the tabs down once more when the window closes, so that the
    /// last folder and the cursor of each tab are the ones the next start
    /// finds. By then the window's view is let go, whichever way it closed.
    pub fn keep_session_on_close(&mut self, cx: &mut Context<Self>) {
        cx.on_release(|this, _| {
            if !this.session_is_handed_over() {
                let _ = this.session(false).save();
            }
        })
        .detach();
    }
}
