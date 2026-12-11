//! The one table of what Estiba can do from the keyboard: each command with
//! its name, the keys that run it and where it applies. The key handler looks
//! a key up here, and the list of commands shows the same rows.
//!
//! A key is written the way it is looked up: `ctrl+shift+c`, `alt+left`,
//! `f5`, `shift+g`, `/`. The modifiers come in that order. A character that is
//! neither a letter nor a digit stands alone, whichever keys it takes to type
//! it: `/` is Shift+7 on a Spanish keyboard.

use gpui::{Context, Window};

use crate::{
    app::{Estiba, Mode},
    cleanup::Page,
    settings::OnSpace,
};

/// Where a command applies. No dialog, menu or text field has the keys in
/// any of them: those take their keys before the table is asked.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scope {
    Anywhere,
    /// Browse, with or without a picture that fills the window.
    BrowseMode,
    /// The folder list of Browse.
    Browse,
    /// The folder list, with what a look below the folder found in it.
    Sweep,
    /// The folder list, with music or a video under the cursor.
    Media,
    /// The folder list, with a PDF under the cursor.
    Pdf,
    /// The folder list, with the bytes of a file in the preview.
    Bytes,
    /// A picture that fills the window.
    Viewer,
    /// That picture, when the settings make Space look at a file.
    Looking,
    DiskMode,
    /// Disk usage before anything is scanned.
    Choosing,
    /// Disk usage with a scan running or done.
    Disk,
    /// Disk usage with results on show.
    DiskResults,
    /// Any page of the deletion list.
    Deletion,
    Marked,
    Suggestions,
    Duplicates,
    Held,
    Log,
}

pub struct Command {
    /// What the command is called where its keys are kept. It never changes.
    pub id: &'static str,
    pub name: &'static str,
    /// The keys it has until the user says otherwise. `Estiba::act` knows
    /// what the first one does, and the command is run by handing it that.
    pub keys: &'static [&'static str],
    pub scope: Scope,
}

const fn command(
    id: &'static str,
    name: &'static str,
    keys: &'static [&'static str],
    scope: Scope,
) -> Command {
    Command {
        id,
        name,
        keys,
        scope,
    }
}

/// The command that opens the list of all the others.
pub const SHOW_COMMANDS: &str = "commands";

/// Every command. When a key belongs to two that apply at once, the one
/// that comes first has it.
pub const COMMANDS: &[Command] = &[
    command(
        SHOW_COMMANDS,
        "Show every command",
        &["ctrl+shift+p", "?"],
        Scope::Anywhere,
    ),
    command(
        "go-to",
        "Go to a folder by name",
        &["ctrl+g"],
        Scope::Anywhere,
    ),
    command(
        "find",
        "Find a file by name in the scan",
        &["ctrl+p"],
        Scope::Anywhere,
    ),
    command(
        "bookmark",
        "Bookmark the open folder, or take it out",
        &["ctrl+d"],
        Scope::Anywhere,
    ),
    command(
        "type-path",
        "Type a path",
        &["ctrl+l", "alt+d"],
        Scope::Anywhere,
    ),
    command("back", "Back", &["alt+left"], Scope::Anywhere),
    command("forward", "Forward", &["alt+right"], Scope::Anywhere),
    command(
        "parent",
        "Up to the parent folder",
        &["alt+up"],
        Scope::Anywhere,
    ),
    command("browse", "Browse", &["ctrl+1", "alt+1"], Scope::Anywhere),
    command(
        "disk-usage",
        "Disk usage",
        &["ctrl+2", "alt+2"],
        Scope::Anywhere,
    ),
    command(
        "deletion-list",
        "Deletion list",
        &["ctrl+3", "alt+3"],
        Scope::Anywhere,
    ),
    command("new-tab", "New tab", &["ctrl+t"], Scope::Anywhere),
    command("close-tab", "Close the tab", &["ctrl+w"], Scope::Anywhere),
    command("next-tab", "Next tab", &["ctrl+tab"], Scope::Anywhere),
    command(
        "previous-tab",
        "Previous tab",
        &["ctrl+shift+tab"],
        Scope::Anywhere,
    ),
    command(
        "hidden-files",
        "Show or hide hidden files",
        &["ctrl+h"],
        Scope::Anywhere,
    ),
    command(
        "read-again",
        "Read the folder and the drives again",
        &["ctrl+r"],
        Scope::Anywhere,
    ),
    command(
        "undo",
        "Undo the last file operation",
        &["ctrl+z"],
        Scope::Anywhere,
    ),
    command(
        "copies",
        "List the copies and moves",
        &["ctrl+j"],
        Scope::Anywhere,
    ),
    command("settings", "Settings", &["ctrl+,"], Scope::Anywhere),
    command("about", "Version and updates", &["f1"], Scope::Anywhere),
    command("quit", "Quit Estiba", &["ctrl+q"], Scope::Anywhere),
    // Browse.
    command("select-all", "Select all", &["ctrl+a"], Scope::BrowseMode),
    command(
        "invert-selection",
        "Invert the selection",
        &["ctrl+i"],
        Scope::BrowseMode,
    ),
    command("copy", "Copy", &["ctrl+c"], Scope::BrowseMode),
    command("cut", "Cut", &["ctrl+x"], Scope::BrowseMode),
    command("paste", "Paste", &["ctrl+v"], Scope::BrowseMode),
    command(
        "copy-across",
        "Copy to the other pane",
        &["ctrl+shift+c"],
        Scope::BrowseMode,
    ),
    command(
        "move-across",
        "Move to the other pane",
        &["ctrl+shift+x"],
        Scope::BrowseMode,
    ),
    command(
        "new-folder",
        "New folder",
        &["ctrl+shift+n"],
        Scope::BrowseMode,
    ),
    command(
        "search-below",
        "Search below the open folder, by name or in the files",
        &["ctrl+f"],
        Scope::Browse,
    ),
    command(
        "flat-view",
        "List every file below the open folder, or the folder again",
        &["ctrl+shift+f"],
        Scope::Browse,
    ),
    command(
        "show-in-folder",
        "Show what was found in its folder",
        &["ctrl+enter"],
        Scope::Sweep,
    ),
    command("media.play", "Play or pause", &["p"], Scope::Media),
    command("media.back", "Back 10 seconds", &[","], Scope::Media),
    command("media.forward", "Forward 10 seconds", &["."], Scope::Media),
    command("media.quieter", "Volume down", &["-"], Scope::Media),
    command("media.louder", "Volume up", &["+", "="], Scope::Media),
    command(
        "pdf.previous",
        "Previous page of the PDF",
        &[","],
        Scope::Pdf,
    ),
    command("pdf.next", "Next page of the PDF", &["."], Scope::Pdf),
    command(
        "bytes.back",
        "Back one screen of bytes",
        &[","],
        Scope::Bytes,
    ),
    command(
        "bytes.forward",
        "Forward one screen of bytes",
        &["."],
        Scope::Bytes,
    ),
    command("browse.filter", "Filter this folder", &["/"], Scope::Browse),
    command(
        "browse.menu",
        "Menu for the item under the cursor",
        &["shift+f10", "apps", "menu"],
        Scope::Browse,
    ),
    command("browse.rename", "Rename", &["f2"], Scope::Browse),
    command(
        "browse.second-pane",
        "Open a second pane, or close it",
        &["f3"],
        Scope::Browse,
    ),
    command(
        "browse.other-pane",
        "Go to the other pane",
        &["tab"],
        Scope::Browse,
    ),
    command(
        "browse.whole-window",
        "Give the picture the whole window",
        &["f"],
        Scope::Browse,
    ),
    command("browse.next-sort", "Next sort order", &["s"], Scope::Browse),
    command(
        "browse.reverse-sort",
        "Reverse the sort order",
        &["shift+s"],
        Scope::Browse,
    ),
    command(
        "browse.next-layout",
        "Next layout: columns, details, thumbnails",
        &["v"],
        Scope::Browse,
    ),
    command("browse.down", "Move down", &["down", "j"], Scope::Browse),
    command("browse.up", "Move up", &["up", "k"], Scope::Browse),
    command(
        "browse.page-down",
        "A page down",
        &["pagedown"],
        Scope::Browse,
    ),
    command("browse.page-up", "A page up", &["pageup"], Scope::Browse),
    command("browse.first", "First", &["home", "g"], Scope::Browse),
    command("browse.last", "Last", &["end", "shift+g"], Scope::Browse),
    command(
        "browse.open",
        "Open the folder or file",
        &["enter"],
        Scope::Browse,
    ),
    command(
        "browse.right",
        "Open, or move right in thumbnails",
        &["right", "l"],
        Scope::Browse,
    ),
    command(
        "browse.left",
        "Parent folder, or move left in thumbnails",
        &["left", "h"],
        Scope::Browse,
    ),
    command(
        "browse.parent",
        "Parent folder",
        &["backspace"],
        Scope::Browse,
    ),
    command(
        "browse.space",
        "Select, or look at the file when the settings say so",
        &["space"],
        Scope::Browse,
    ),
    command("browse.select", "Select", &["insert"], Scope::Browse),
    command(
        "browse.select-down",
        "Select down",
        &["shift+down"],
        Scope::Browse,
    ),
    command(
        "browse.select-up",
        "Select up",
        &["shift+up"],
        Scope::Browse,
    ),
    command(
        "browse.select-page-down",
        "Select a page down",
        &["shift+pagedown"],
        Scope::Browse,
    ),
    command(
        "browse.select-page-up",
        "Select a page up",
        &["shift+pageup"],
        Scope::Browse,
    ),
    command(
        "browse.select-to-first",
        "Select up to the first",
        &["shift+home"],
        Scope::Browse,
    ),
    command(
        "browse.select-to-last",
        "Select down to the last",
        &["shift+end"],
        Scope::Browse,
    ),
    command(
        "browse.mark",
        "Mark or unmark for deletion",
        &["m"],
        Scope::Browse,
    ),
    command(
        "browse.recycle",
        "Move to the Recycle Bin",
        &["delete"],
        Scope::Browse,
    ),
    command(
        "browse.delete-forever",
        "Delete permanently",
        &["shift+delete"],
        Scope::Browse,
    ),
    command("browse.refresh", "Refresh", &["f5"], Scope::Browse),
    command(
        "browse.back-out",
        "Back out: the selection, the filter, a running copy",
        &["escape"],
        Scope::Browse,
    ),
    // A picture that fills the window.
    command(
        "viewer.close",
        "Close the picture",
        &["escape", "f"],
        Scope::Viewer,
    ),
    command(
        "viewer.look-away",
        "Close the picture that Space opened",
        &["space"],
        Scope::Looking,
    ),
    command("viewer.next", "Next picture", &["pagedown"], Scope::Viewer),
    command(
        "viewer.previous",
        "Previous picture",
        &["pageup"],
        Scope::Viewer,
    ),
    command("viewer.first", "First picture", &["home"], Scope::Viewer),
    command("viewer.last", "Last picture", &["end"], Scope::Viewer),
    command(
        "viewer.right",
        "Next picture, or right in a zoomed one",
        &["right", "l"],
        Scope::Viewer,
    ),
    command(
        "viewer.left",
        "Previous picture, or left in a zoomed one",
        &["left", "h"],
        Scope::Viewer,
    ),
    command(
        "viewer.down",
        "Down in a zoomed picture",
        &["down", "j"],
        Scope::Viewer,
    ),
    command(
        "viewer.up",
        "Up in a zoomed picture",
        &["up", "k"],
        Scope::Viewer,
    ),
    command("viewer.zoom-in", "Zoom in", &["+", "="], Scope::Viewer),
    command("viewer.zoom-out", "Zoom out", &["-"], Scope::Viewer),
    command(
        "viewer.fit",
        "Fit the picture to the window",
        &["0"],
        Scope::Viewer,
    ),
    command("viewer.real-size", "Real size", &["1"], Scope::Viewer),
    command("viewer.turn", "Turn the picture", &["r"], Scope::Viewer),
    command(
        "viewer.turn-back",
        "Turn the picture the other way",
        &["shift+r"],
        Scope::Viewer,
    ),
    command(
        "viewer.slideshow",
        "Start or stop the slideshow",
        &["p"],
        Scope::Viewer,
    ),
    command("viewer.open", "Open the picture", &["enter"], Scope::Viewer),
    command(
        "viewer.mark",
        "Mark or unmark for deletion",
        &["m"],
        Scope::Viewer,
    ),
    command(
        "viewer.recycle",
        "Move to the Recycle Bin",
        &["delete"],
        Scope::Viewer,
    ),
    command(
        "viewer.delete-forever",
        "Delete permanently",
        &["shift+delete"],
        Scope::Viewer,
    ),
    // Disk usage. A drive is scanned with its letter, which is no command:
    // the drives are not the same on every computer.
    command(
        "disk.export",
        "Export the scan to CSV",
        &["ctrl+s"],
        Scope::DiskMode,
    ),
    command(
        "disk.save-map",
        "Save the map as a picture",
        &["ctrl+shift+s"],
        Scope::DiskMode,
    ),
    command(
        "disk.open-saved",
        "Open a saved scan",
        &["ctrl+o"],
        Scope::DiskMode,
    ),
    command(
        "scan.folder",
        "Scan the open folder",
        &["enter"],
        Scope::Choosing,
    ),
    command(
        "scan.every-drive",
        "Scan every drive",
        &["ctrl+a"],
        Scope::Choosing,
    ),
    command("disk.filter", "Filter the scan", &["/"], Scope::DiskResults),
    command("disk.next-list", "Next list", &["tab"], Scope::DiskResults),
    command(
        "disk.previous-list",
        "Previous list",
        &["shift+tab"],
        Scope::DiskResults,
    ),
    command(
        "disk.zoom-in",
        "Zoom the map into the folder",
        &["z"],
        Scope::DiskResults,
    ),
    command(
        "disk.zoom-out",
        "Zoom the map out",
        &["shift+z"],
        Scope::DiskResults,
    ),
    command(
        "disk.ages",
        "File types, or files by age",
        &["a"],
        Scope::DiskResults,
    ),
    command(
        "disk.compare",
        "Compare with the scan before, or stop comparing",
        &["c"],
        Scope::DiskResults,
    ),
    command(
        "disk.compare-saved",
        "Compare with a saved scan",
        &["shift+c"],
        Scope::DiskResults,
    ),
    command(
        "disk.back-out",
        "Back out, or stop the scan",
        &["escape"],
        Scope::Disk,
    ),
    command("disk.down", "Move down", &["down", "j"], Scope::Disk),
    command("disk.up", "Move up", &["up", "k"], Scope::Disk),
    command("disk.page-down", "A page down", &["pagedown"], Scope::Disk),
    command("disk.page-up", "A page up", &["pageup"], Scope::Disk),
    command("disk.first", "First", &["home", "g"], Scope::Disk),
    command("disk.last", "Last", &["end", "shift+g"], Scope::Disk),
    command(
        "disk.open",
        "Open the folder in the tree",
        &["right", "l"],
        Scope::Disk,
    ),
    command(
        "disk.close",
        "Close the folder, or go to the one it is in",
        &["left", "h", "backspace"],
        Scope::Disk,
    ),
    command(
        "disk.show",
        "Show in Browse, or narrow the scan to the file type",
        &["enter"],
        Scope::Disk,
    ),
    command(
        "disk.mark",
        "Mark or unmark for deletion",
        &["m"],
        Scope::Disk,
    ),
    command(
        "disk.pick",
        "Mark, or narrow the scan to the file type",
        &["space"],
        Scope::Disk,
    ),
    command(
        "disk.recycle",
        "Move to the Recycle Bin",
        &["delete"],
        Scope::Disk,
    ),
    command(
        "disk.delete-forever",
        "Delete permanently",
        &["shift+delete"],
        Scope::Disk,
    ),
    command("disk.rescan", "Scan again", &["f5"], Scope::Disk),
    // The deletion list and its pages.
    command("list.next-page", "Next page", &["tab"], Scope::Deletion),
    command(
        "list.previous-page",
        "Previous page",
        &["shift+tab"],
        Scope::Deletion,
    ),
    command("marked.down", "Move down", &["down", "j"], Scope::Marked),
    command("marked.up", "Move up", &["up", "k"], Scope::Marked),
    command("marked.first", "First", &["home", "g"], Scope::Marked),
    command("marked.last", "Last", &["end", "shift+g"], Scope::Marked),
    command(
        "marked.keep",
        "Keep or skip the item",
        &["space"],
        Scope::Marked,
    ),
    command(
        "marked.remove",
        "Take the item off the list",
        &["delete", "m", "backspace"],
        Scope::Marked,
    ),
    command(
        "marked.recycle",
        "Move the list to the Recycle Bin",
        &["enter"],
        Scope::Marked,
    ),
    command(
        "marked.delete-forever",
        "Delete the list permanently",
        &["shift+delete"],
        Scope::Marked,
    ),
    command("marked.leave", "Back to Browse", &["escape"], Scope::Marked),
    command(
        "suggestions.down",
        "Move down",
        &["down", "j"],
        Scope::Suggestions,
    ),
    command(
        "suggestions.up",
        "Move up",
        &["up", "k"],
        Scope::Suggestions,
    ),
    command(
        "suggestions.page-down",
        "A page down",
        &["pagedown"],
        Scope::Suggestions,
    ),
    command(
        "suggestions.page-up",
        "A page up",
        &["pageup"],
        Scope::Suggestions,
    ),
    command(
        "suggestions.first",
        "First",
        &["home", "g"],
        Scope::Suggestions,
    ),
    command(
        "suggestions.last",
        "Last",
        &["end", "shift+g"],
        Scope::Suggestions,
    ),
    command(
        "suggestions.add",
        "Add to the list, or take off",
        &["m", "space"],
        Scope::Suggestions,
    ),
    command(
        "suggestions.add-group",
        "Add the whole group, or take it off",
        &["a"],
        Scope::Suggestions,
    ),
    command(
        "suggestions.open",
        "Open the group",
        &["right", "l"],
        Scope::Suggestions,
    ),
    command(
        "suggestions.close",
        "Close the group, or go to its heading",
        &["left", "h", "backspace"],
        Scope::Suggestions,
    ),
    command(
        "suggestions.show",
        "Show in Browse, or open and close the group",
        &["enter"],
        Scope::Suggestions,
    ),
    command(
        "suggestions.leave",
        "Back to Browse",
        &["escape"],
        Scope::Suggestions,
    ),
    command(
        "duplicates.down",
        "Move down",
        &["down", "j"],
        Scope::Duplicates,
    ),
    command("duplicates.up", "Move up", &["up", "k"], Scope::Duplicates),
    command(
        "duplicates.page-down",
        "A page down",
        &["pagedown"],
        Scope::Duplicates,
    ),
    command(
        "duplicates.page-up",
        "A page up",
        &["pageup"],
        Scope::Duplicates,
    ),
    command(
        "duplicates.first",
        "First",
        &["home", "g"],
        Scope::Duplicates,
    ),
    command(
        "duplicates.last",
        "Last",
        &["end", "shift+g"],
        Scope::Duplicates,
    ),
    command(
        "duplicates.add",
        "Add the copy to the list, or every copy but one",
        &["m", "space"],
        Scope::Duplicates,
    ),
    command(
        "duplicates.all-but-one",
        "Add every copy but one",
        &["a"],
        Scope::Duplicates,
    ),
    command(
        "duplicates.open",
        "Open the group",
        &["right", "l"],
        Scope::Duplicates,
    ),
    command(
        "duplicates.close",
        "Close the group, or go to its heading",
        &["left", "h", "backspace"],
        Scope::Duplicates,
    ),
    command(
        "duplicates.show",
        "Show in Browse, open the group, or look for duplicates",
        &["enter"],
        Scope::Duplicates,
    ),
    command(
        "duplicates.look-again",
        "Look for duplicates again",
        &["f5"],
        Scope::Duplicates,
    ),
    command(
        "duplicates.leave",
        "Stop the search, or back to Browse",
        &["escape"],
        Scope::Duplicates,
    ),
    command("held.down", "Move down", &["down", "j"], Scope::Held),
    command("held.up", "Move up", &["up", "k"], Scope::Held),
    command("held.first", "First", &["home", "g"], Scope::Held),
    command("held.last", "Last", &["end", "shift+g"], Scope::Held),
    command(
        "held.act",
        "Do what the button of the row says",
        &["enter"],
        Scope::Held,
    ),
    command("held.look-again", "Look again", &["f5"], Scope::Held),
    command("held.leave", "Back to Browse", &["escape"], Scope::Held),
    command("log.down", "Move down", &["down", "j"], Scope::Log),
    command("log.up", "Move up", &["up", "k"], Scope::Log),
    command("log.page-down", "A page down", &["pagedown"], Scope::Log),
    command("log.page-up", "A page up", &["pageup"], Scope::Log),
    command("log.first", "First", &["home", "g"], Scope::Log),
    command("log.last", "Last", &["end", "shift+g"], Scope::Log),
    command("log.open", "Open the deletion", &["right", "l"], Scope::Log),
    command(
        "log.close",
        "Close the deletion, or go to its heading",
        &["left", "h", "backspace"],
        Scope::Log,
    ),
    command(
        "log.show",
        "Open the deletion, or show where the item was",
        &["enter"],
        Scope::Log,
    ),
    command("log.leave", "Back to Browse", &["escape"], Scope::Log),
];

/// The command with that name. Every name asked for is in the table.
pub fn find(id: &str) -> &'static Command {
    COMMANDS
        .iter()
        .find(|command| command.id == id)
        .unwrap_or(&COMMANDS[0])
}

/// A key as it is looked up in the table.
pub fn chord(key: &str, typed: Option<&str>, shift: bool, control: bool, alt: bool) -> String {
    let mut chord = String::new();
    if control {
        chord.push_str("ctrl+");
    }
    if alt {
        chord.push_str("alt+");
    }
    let symbol = typed
        .filter(|_| !control && !alt)
        .and_then(|typed| {
            let mut letters = typed.chars();
            letters.next().filter(|_| letters.next().is_none())
        })
        .filter(|letter| {
            !letter.is_alphanumeric() && !letter.is_whitespace() && !letter.is_control()
        });
    if let Some(symbol) = symbol {
        chord.push(symbol);
        return chord;
    }
    if shift {
        chord.push_str("shift+");
    }
    chord.push_str(key);
    chord
}

/// A key of the table as `Estiba::act` takes it.
pub struct Pressed<'a> {
    pub key: &'a str,
    /// The character it types, for the keys that are one.
    pub typed: Option<&'a str>,
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
}

pub fn pressed(chord: &str) -> Pressed<'_> {
    let mut key = chord;
    let mut strip = |modifier: &str| match key.strip_prefix(modifier) {
        Some(rest) if !rest.is_empty() => {
            key = rest;
            true
        }
        _ => false,
    };
    let control = strip("ctrl+");
    let alt = strip("alt+");
    let shift = strip("shift+");
    let symbol = key
        .chars()
        .next()
        .is_some_and(|letter| key.len() == letter.len_utf8() && !letter.is_alphanumeric());
    Pressed {
        key,
        typed: (symbol && !control && !alt).then_some(key),
        shift,
        control,
        alt,
    }
}

/// A key as it is shown: `Ctrl+Shift+C`, `↓`, `Esc`.
pub fn label(chord: &str) -> String {
    let pressed = pressed(chord);
    let key = match pressed.key {
        "down" => "\u{2193}".to_string(),
        "up" => "\u{2191}".to_string(),
        "left" => "\u{2190}".to_string(),
        "right" => "\u{2192}".to_string(),
        "escape" => "Esc".to_string(),
        "pagedown" => "Page Down".to_string(),
        "pageup" => "Page Up".to_string(),
        "apps" | "menu" => "Menu".to_string(),
        key => {
            let mut letters = key.chars();
            match letters.next() {
                Some(first) => first.to_uppercase().chain(letters).collect(),
                None => String::new(),
            }
        }
    };
    let mut label = String::new();
    for (held, name) in [
        (pressed.control, "Ctrl+"),
        (pressed.alt, "Alt+"),
        (pressed.shift, "Shift+"),
    ] {
        if held {
            label.push_str(name);
        }
    }
    label + &key
}

/// The keys of a command as one line: `↓ J`.
pub fn labels(keys: &[&str]) -> String {
    let mut shown: Vec<String> = Vec::new();
    for key in keys {
        let label = label(key);
        if !shown.contains(&label) {
            shown.push(label);
        }
    }
    shown.join("  ")
}

impl Estiba {
    pub fn in_scope(&self, scope: Scope) -> bool {
        let browse = self.mode == Mode::Browse;
        let list = browse && self.viewer.is_none();
        let disk = self.mode == Mode::Disk;
        let page = |page: Page| self.mode == Mode::Deletion && self.cleanup.page == page;
        match scope {
            Scope::Anywhere => true,
            Scope::BrowseMode => browse,
            Scope::Browse => list,
            Scope::Sweep => list && self.tab().sweep.is_some(),
            Scope::Media => list && self.media.is_some(),
            Scope::Pdf => list && self.media.is_none() && self.pdf.is_some(),
            Scope::Bytes => list && self.previews.hex.is_some(),
            Scope::Viewer => browse && self.viewer.is_some(),
            Scope::Looking => {
                browse && self.viewer.is_some() && self.choices.space == OnSpace::Look
            }
            Scope::DiskMode => disk,
            Scope::Choosing => disk && self.choosing_scan(),
            Scope::Disk => disk && !self.choosing_scan(),
            Scope::DiskResults => disk && self.scan.is_some(),
            Scope::Deletion => self.mode == Mode::Deletion,
            Scope::Marked => page(Page::Marked),
            Scope::Suggestions => page(Page::Suggestions),
            Scope::Duplicates => page(Page::Duplicates),
            Scope::Held => page(Page::Windows),
            Scope::Log => page(Page::Log),
        }
    }

    /// The command a key runs where the user is now.
    pub fn command_for(&self, chord: &str) -> Option<&'static Command> {
        COMMANDS
            .iter()
            .find(|command| command.keys.contains(&chord) && self.in_scope(command.scope))
    }

    /// Runs a command the way its first key does.
    pub fn run_command(
        &mut self,
        command: &'static Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pressed = pressed(command.keys[0]);
        self.act(
            pressed.key,
            pressed.typed,
            pressed.shift,
            pressed.control,
            pressed.alt,
            window,
            cx,
        );
    }

    /// The commands that can run where the user is now, in the order of the
    /// table.
    pub fn commands_here(&self) -> Vec<&'static Command> {
        COMMANDS
            .iter()
            .filter(|command| self.in_scope(command.scope))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_has_its_own_name_in_the_settings_and_a_key() {
        for (index, command) in COMMANDS.iter().enumerate() {
            assert!(!command.name.is_empty() && !command.keys.is_empty());
            assert!(
                COMMANDS[..index].iter().all(|other| other.id != command.id),
                "{} is there twice",
                command.id
            );
        }
    }

    #[test]
    fn a_key_runs_one_command_in_one_place() {
        for (index, command) in COMMANDS.iter().enumerate() {
            for key in command.keys {
                let taken = COMMANDS[..index]
                    .iter()
                    .find(|other| other.scope == command.scope && other.keys.contains(key));
                assert!(
                    taken.is_none(),
                    "{key} runs {} and {}",
                    taken.map_or("", |other| other.id),
                    command.id
                );
            }
        }
    }

    #[test]
    fn the_keys_of_the_table_are_written_the_way_they_are_looked_up() {
        for command in COMMANDS {
            for key in command.keys {
                let pressed = pressed(key);
                let again = chord(
                    pressed.key,
                    pressed.typed,
                    pressed.shift,
                    pressed.control,
                    pressed.alt,
                );
                assert_eq!(&again, key, "in {}", command.id);
            }
        }
    }

    #[test]
    fn a_key_is_looked_up_by_what_it_types_when_that_is_no_letter() {
        // Shift+7 on a Spanish keyboard, and the key of its own on another.
        assert_eq!(chord("7", Some("/"), true, false, false), "/");
        assert_eq!(chord("/", Some("/"), false, false, false), "/");
        assert_eq!(chord("=", Some("+"), true, false, false), "+");
        assert_eq!(chord("g", Some("G"), true, false, false), "shift+g");
        assert_eq!(chord("1", Some("1"), false, false, false), "1");
        assert_eq!(chord("space", Some(" "), false, false, false), "space");
        assert_eq!(chord("c", None, true, true, false), "ctrl+shift+c");
        assert_eq!(chord(",", None, false, true, false), "ctrl+,");
        assert_eq!(chord("left", None, false, false, true), "alt+left");
        assert_eq!(chord("f10", None, true, false, false), "shift+f10");

        let plus = pressed("+");
        assert_eq!((plus.key, plus.typed, plus.shift), ("+", Some("+"), false));
        let comma = pressed("ctrl+,");
        assert_eq!((comma.key, comma.typed, comma.control), (",", None, true));
    }

    #[test]
    fn keys_are_shown_the_way_they_are_printed_on_them() {
        assert_eq!(label("ctrl+shift+c"), "Ctrl+Shift+C");
        assert_eq!(label("alt+left"), "Alt+\u{2190}");
        assert_eq!(label("shift+delete"), "Shift+Delete");
        assert_eq!(label("escape"), "Esc");
        assert_eq!(label("pagedown"), "Page Down");
        assert_eq!(label("f5"), "F5");
        assert_eq!(label("/"), "/");
        assert_eq!(label("ctrl+,"), "Ctrl+,");
        assert_eq!(labels(&["down", "j"]), "\u{2193}  J");
        assert_eq!(labels(&["shift+f10", "apps", "menu"]), "Shift+F10  Menu");
    }
}
