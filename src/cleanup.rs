//! Clearing out beyond the list of marks: the warnings an item carries, and
//! the look at the disk that finds them before anything is deleted.

use std::path::{Path, PathBuf};

use gpui::{AppContext as _, Context};

use crate::{
    app::{Checked, Confirm, Estiba},
    caution::{self, Caution},
    files,
};

impl Estiba {
    /// Run before every frame. Starts the look for warnings that an open
    /// dialog is still waiting for.
    pub fn sync_cleanup(&mut self, cx: &mut Context<Self>) {
        let Some(confirm) = &mut self.confirm else {
            return;
        };
        if confirm.checked != Checked::NotYet {
            return;
        }
        confirm.checked = Checked::Looking;
        let paths = confirm.paths.clone();
        cx.spawn(async move |this, cx| {
            let targets = paths.clone();
            let found = cx
                .background_spawn(async move { caution::inspect_all(&targets) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.take_cautions(&paths, &found);
                if let Some(confirm) = &mut this.confirm
                    && confirm.paths == paths
                {
                    confirm.cautions = found;
                    confirm.checked = Checked::Done;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Looks at what was just marked, in the background, and says so when
    /// something on it belongs to Windows or is open in a program.
    pub fn inspect_marks(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let targets = paths.clone();
            let found = cx
                .background_spawn(async move { caution::inspect_all(&targets) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.take_cautions(&paths, &found);
                let warned: Vec<&(PathBuf, Caution)> = found
                    .iter()
                    .filter(|(path, _)| this.is_marked(path))
                    .collect();
                let mut items: Vec<&Path> = warned.iter().map(|(path, _)| path.as_path()).collect();
                items.dedup();
                match (items.as_slice(), warned.first()) {
                    ([only], Some((_, caution))) => {
                        this.notice = Some(
                            format!(
                                "Marked {}, with a warning: {}.",
                                name_of(only),
                                lower_first(&caution.note())
                            )
                            .into(),
                        );
                    }
                    ([_, ..], _) => {
                        this.notice = Some(
                            format!(
                                "{} a warning. The deletion list says why.",
                                files::plural(
                                    items.len() as u64,
                                    "marked item carries",
                                    "marked items carry"
                                )
                            )
                            .into(),
                        );
                    }
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The warnings already found for `paths`, from the marks that carry
    /// them.
    pub fn known_cautions(&self, paths: &[PathBuf]) -> Vec<(PathBuf, Caution)> {
        self.marks
            .iter()
            .filter(|mark| paths.contains(&mark.path))
            .flat_map(|mark| {
                mark.cautions
                    .iter()
                    .map(|caution| (mark.path.clone(), caution.clone()))
            })
            .collect()
    }

    /// Replaces what the marks among `paths` say with what a fresh look found.
    fn take_cautions(&mut self, paths: &[PathBuf], found: &[(PathBuf, Caution)]) {
        for mark in &mut self.marks {
            if paths.contains(&mark.path) {
                mark.cautions = found
                    .iter()
                    .filter(|(path, _)| path == &mark.path)
                    .map(|(_, caution)| caution.clone())
                    .collect();
            }
        }
    }

    /// Moves to the Recycle Bin, unless something carries a warning: then it
    /// asks first, and says what the warning is.
    pub fn recycle_with_care(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() || self.deleting {
            return;
        }
        self.deleting = true;
        self.notice = Some("Looking at what is in use\u{2026}".into());
        cx.spawn(async move |this, cx| {
            let targets = paths.clone();
            let found = cx
                .background_spawn(async move { caution::inspect_all(&targets) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.deleting = false;
                this.take_cautions(&paths, &found);
                if found.is_empty() {
                    this.delete_now(paths, false, cx);
                } else {
                    this.notice = None;
                    this.confirm = Some(Confirm {
                        paths,
                        total: 0,
                        permanently: false,
                        cautions: found,
                        checked: Checked::Done,
                        on_delete_button: false,
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The dialog's own button: does what it asked about.
    pub fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        if let Some(confirm) = self.confirm.take() {
            self.delete_now(confirm.paths, confirm.permanently, cx);
        }
    }
}

pub fn name_of(path: &Path) -> String {
    match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => path.display().to_string(),
    }
}

fn lower_first(text: &str) -> String {
    let mut letters = text.chars();
    match letters.next() {
        Some(first) => first.to_lowercase().chain(letters).collect(),
        None => String::new(),
    }
}
