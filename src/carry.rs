//! Files carried between Estiba and other programs: dragged out of a pane,
//! dropped into one, and handed to the menu Explorer has for them.

use std::path::PathBuf;

use gpui::Context;

use crate::{
    app::{Estiba, Tab},
    explorer,
    files::Layout,
    lang::t,
    ops, special,
};

/// How far from the left of a pane the name of a row begins: the margin, the
/// gutter of the marks and the icon.
const NAME_FROM: f32 = 52.;

/// The width a character of a name is taken to have.
const NAME_CHAR: f32 = 7.2;

#[derive(Default)]
pub struct Carry {
    /// Where the menu of Estiba last opened, across and down the window.
    /// The menu of Explorer opens there in its place.
    pub menu_at: (f32, f32),
    /// The folder of the pane the last drag out of the window began in.
    out_of: Option<PathBuf>,
}

/// The entry a press takes hold of, to drag it out: the one at `place` when
/// the press is on its icon or its name, `across` from the left of the list.
/// A press on the rest of a row begins a box, as one on no row does. What a
/// pane shows that is not a file on disk cannot be taken anywhere.
pub fn grabbed(tab: &Tab, place: usize, across: f32) -> Option<PathBuf> {
    if tab.packed || special::is_bin(&tab.dir) {
        return None;
    }
    let entry = tab.entries.get(*tab.view.get(place)?)?;
    let name = entry.name.chars().count() as f32 * NAME_CHAR;
    let on_name = tab.layout == Layout::Grid || across <= NAME_FROM + name + 8.;
    on_name.then(|| entry.path.clone())
}

impl Estiba {
    /// Opens the menu Explorer has for what is selected, or else for what is
    /// under the cursor, where the menu of Estiba was. Windows draws it and
    /// runs what is chosen in it.
    pub fn shell_menu(&mut self) {
        let paths: Vec<PathBuf> = self.targets().into_iter().map(|entry| entry.path).collect();
        let (x, y) = self.carry.menu_at;
        if !explorer::show_menu(paths, x, y) {
            self.notice = Some(t("Windows could not be asked for its menu.").into());
        }
    }

    /// Hands the entry at `path` to Windows as a drag other programs can
    /// take, with everything selected when it is part of the selection.
    pub fn drag_out(&mut self, path: PathBuf) {
        let tab = self.tab();
        let paths = if tab.selected.contains(&path) {
            tab.view
                .iter()
                .map(|&index| &tab.entries[index].path)
                .filter(|path| tab.selected.contains(*path))
                .cloned()
                .collect()
        } else {
            vec![path]
        };
        let out_of = tab.dir.clone();
        self.carry.out_of = Some(out_of);
        explorer::drag(paths);
    }

    /// Files dropped on a pane, from another program or from the other
    /// pane: they are copied into its folder, or moved there with Shift
    /// held, through the queue of copies. What is dropped on the folder it
    /// is already in stays as it is.
    pub fn dropped(&mut self, left: bool, paths: &[PathBuf], cx: &mut Context<Self>) {
        self.focus_pane(left);
        if let Some(why) = self.place_refuses() {
            self.notice = Some(why.into());
            return;
        }
        let folder = self.tab().dir.clone();
        // A drag that began in this pane and ends in it carries nothing
        // anywhere, wherever below its folder the files are.
        if explorer::dragging() && self.carry.out_of.as_ref() == Some(&folder) {
            return;
        }
        let sources: Vec<PathBuf> = paths
            .iter()
            .filter(|path| path.parent() != Some(folder.as_path()))
            .cloned()
            .collect();
        if sources.is_empty() {
            self.notice = Some(t("What was dropped is already in this folder.").into());
            return;
        }
        let kind = if explorer::shift_down() {
            ops::Kind::Move
        } else {
            ops::Kind::Copy
        };
        self.end_sweep(None);
        self.transfer(kind, sources, folder, cx);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::{files::Entry, theme::Category};

    fn tab() -> Tab {
        let mut tab = Tab::new(PathBuf::from(r"C:\hold"));
        tab.entries = std::rc::Rc::new(vec![Entry {
            name: "crate.txt".into(),
            path: PathBuf::from(r"C:\hold\crate.txt"),
            is_dir: false,
            size: 3,
            modified: None,
            category: Category::Documents,
            hidden: false,
            cloud: false,
        }]);
        tab.view = vec![0];
        tab
    }

    #[test]
    fn a_press_on_a_name_takes_hold_and_one_beside_it_does_not() {
        let mut tab = tab();
        let path = Path::new(r"C:\hold\crate.txt");
        assert_eq!(grabbed(&tab, 0, 30.).as_deref(), Some(path));
        assert_eq!(grabbed(&tab, 0, 110.).as_deref(), Some(path));
        assert_eq!(grabbed(&tab, 0, 300.), None);
        assert_eq!(grabbed(&tab, 1, 30.), None);
        // A thumbnail is all handle.
        tab.layout = Layout::Grid;
        assert_eq!(grabbed(&tab, 0, 300.).as_deref(), Some(path));
        // Nothing leaves an archive by being dragged.
        tab.packed = true;
        assert_eq!(grabbed(&tab, 0, 30.), None);
    }
}
