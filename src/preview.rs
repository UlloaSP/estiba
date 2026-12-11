//! What the preview works out in the background for the file under the
//! cursor, beyond the page of a PDF and the player: the bytes of a file
//! that has no other preview.

use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::SystemTime,
};

use gpui::{AppContext as _, Context, Pixels, ScrollDelta, px};

use crate::{
    app::{Estiba, Preview},
    hex,
};

/// The height of a line of bytes, the same as a line of code.
pub const HEX_LINE_H: f32 = 18.;
/// The pieces of a file kept in memory: those on show and their neighbours.
const PIECES_KEPT: usize = 24;

#[derive(Default)]
pub struct Previews {
    pub hex: Option<Hex>,
}

/// The room the bytes had at the last draw, which says how many fit.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Room {
    pub width: f32,
    pub height: f32,
    /// How wide one character of the mono face is.
    pub advance: f32,
}

/// The file whose bytes are on show, and the part of it read so far.
pub struct Hex {
    pub path: PathBuf,
    pub size: u64,
    modified: Option<SystemTime>,
    /// The offset of the first byte on show.
    pub top: u64,
    /// The part of a line the wheel has turned and not yet moved.
    turned: f32,
    pieces: HashMap<u64, Arc<Vec<u8>>>,
    asked: HashSet<u64>,
    pub failed: Option<&'static str>,
    pub room: Rc<Cell<Room>>,
}

impl Hex {
    fn new(path: PathBuf, size: u64, modified: Option<SystemTime>) -> Self {
        Hex {
            path,
            size,
            modified,
            top: 0,
            turned: 0.,
            pieces: HashMap::new(),
            asked: HashSet::new(),
            failed: None,
            room: Rc::new(Cell::new(Room::default())),
        }
    }

    pub fn digits(&self) -> usize {
        hex::offset_digits(self.size)
    }

    /// How many bytes a line holds in the room there is. Before the first
    /// draw has measured it, the narrowest.
    pub fn per_line(&self) -> usize {
        let room = self.room.get();
        let columns = if room.advance > 0. {
            (room.width / room.advance) as usize
        } else {
            0
        };
        hex::bytes_per_line(columns, self.digits())
    }

    /// How many whole lines fit.
    pub fn lines_shown(&self) -> u64 {
        ((self.room.get().height / HEX_LINE_H) as u64).max(1)
    }

    fn lines(&self) -> u64 {
        self.size.div_ceil(self.per_line() as u64)
    }

    /// Whether there is more than fits, so that the keys have somewhere to go.
    pub fn scrolls(&self) -> bool {
        self.failed.is_none() && self.lines() > self.lines_shown()
    }

    /// The bytes of the line that starts at `offset`, once they are read.
    pub fn line_bytes(&self, offset: u64) -> Option<&[u8]> {
        let piece = self.pieces.get(&(offset / hex::PIECE))?;
        let start = ((offset % hex::PIECE) as usize).min(piece.len());
        let end = (start + self.per_line()).min(piece.len());
        Some(&piece[start..end])
    }

    /// Moves by lines, and stops at either end with the last line at the
    /// bottom.
    fn scroll(&mut self, lines: i64) {
        let per_line = self.per_line() as u64;
        let last = self.lines().saturating_sub(self.lines_shown());
        let line = (self.top / per_line).saturating_add_signed(lines).min(last);
        self.top = line * per_line;
    }
}

impl Estiba {
    /// Run before every frame. Opens the bytes of the file under the cursor
    /// when that is its preview, lets go of them when it is not, and reads
    /// the part on show.
    pub fn sync_previews(&mut self, cx: &mut Context<Self>) {
        let tab = self.tab();
        let wanted = match (&tab.preview, tab.current()) {
            (Preview::Hex, Some(entry)) => Some((entry.path.clone(), entry.size, entry.modified)),
            _ => None,
        };
        let Some((path, size, modified)) = wanted else {
            self.previews.hex = None;
            return;
        };
        let hex = match &mut self.previews.hex {
            Some(hex) if hex.path == path => {
                // The file was written to: what was read is stale.
                if hex.size != size || hex.modified != modified {
                    hex.size = size;
                    hex.modified = modified;
                    hex.pieces.clear();
                    hex.asked.clear();
                    hex.failed = None;
                }
                hex
            }
            slot => slot.insert(Hex::new(path, size, modified)),
        };
        // A narrower line after a resize leaves the top in the middle of one.
        hex.scroll(0);
        if hex.failed.is_some() {
            return;
        }
        let shown = hex.lines_shown() * hex.per_line() as u64;
        let first = hex.top / hex::PIECE;
        let last = (hex.top + shown).min(hex.size.saturating_sub(1)) / hex::PIECE;
        if hex.pieces.len() > PIECES_KEPT {
            hex.pieces
                .retain(|piece, _| piece.abs_diff(first) <= PIECES_KEPT as u64 / 4);
        }
        for piece in first..=last {
            if hex.pieces.contains_key(&piece) || !hex.asked.insert(piece) {
                continue;
            }
            let path = hex.path.clone();
            cx.spawn(async move |this, cx| {
                let target = path.clone();
                let read = cx
                    .background_spawn(async move { hex::read_piece(&target, piece) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    // The cursor may be on another file by now.
                    let Some(hex) = &mut this.previews.hex else {
                        return;
                    };
                    if hex.path != path || !hex.asked.remove(&piece) {
                        return;
                    }
                    match read {
                        Ok(bytes) => {
                            hex.pieces.insert(piece, Arc::new(bytes));
                        }
                        Err(error) => {
                            hex.failed = Some(match error.kind() {
                                std::io::ErrorKind::PermissionDenied => {
                                    "Windows keeps this file closed to your account."
                                }
                                std::io::ErrorKind::NotFound => "This file no longer exists.",
                                _ => {
                                    "This file could not be read. Another program may have it \
                                      open."
                                }
                            });
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Goes one screen of bytes forward, or back.
    pub fn hex_page(&mut self, by: i64) {
        if let Some(hex) = &mut self.previews.hex {
            let screen = hex.lines_shown().saturating_sub(1).max(1) as i64;
            hex.scroll(by * screen);
        }
    }

    pub fn hex_wheel(&mut self, delta: ScrollDelta) {
        if let Some(hex) = &mut self.previews.hex {
            let down: Pixels = delta.pixel_delta(px(HEX_LINE_H)).y;
            hex.turned -= f32::from(down) / HEX_LINE_H;
            let lines = hex.turned.trunc();
            hex.turned -= lines;
            hex.scroll(lines as i64);
        }
    }
}
