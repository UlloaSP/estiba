//! The files on the Windows clipboard: what Explorer and other programs
//! copy or cut, and what Estiba hands to them.

use std::{
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
    time::Duration,
};

use windows::{
    Win32::{
        Foundation::{GlobalFree, HANDLE, HGLOBAL},
        System::{
            DataExchange::{
                CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
                OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
            },
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
        },
        UI::Shell::{DragQueryFileW, HDROP},
    },
    core::w,
};

const CF_HDROP: u32 = 15;
const COPY: u32 = 1;
const MOVE: u32 = 2;
/// How long the list of names is before the names start.
const HEADER: u32 = 20;

/// Files that were copied or cut.
#[derive(Debug, PartialEq)]
pub struct Files {
    pub paths: Vec<PathBuf>,
    /// A paste moves them.
    pub cut: bool,
}

/// A number that goes up each time the clipboard changes, whoever does it.
pub fn sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

/// The clipboard, held until this is dropped. Only one program has it at a
/// time, so another may be in the way for a moment.
struct Open;

impl Open {
    fn new() -> Option<Open> {
        for _ in 0..5 {
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Some(Open);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

/// Where a program says whether its files were copied or cut.
fn effect_format() -> u32 {
    unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) }
}

/// The files on the clipboard, when that is what it holds.
pub fn read() -> Option<Files> {
    let _open = Open::new()?;
    let list = unsafe { GetClipboardData(CF_HDROP) }.ok()?;
    let paths = names(HDROP(list.0));
    if paths.is_empty() {
        return None;
    }
    let effect = unsafe { GetClipboardData(effect_format()) }
        .ok()
        .and_then(|handle| {
            let global = HGLOBAL(handle.0);
            if unsafe { GlobalSize(global) } < size_of::<u32>() {
                return None;
            }
            let at = unsafe { GlobalLock(global) } as *const u32;
            if at.is_null() {
                return None;
            }
            let effect = unsafe { at.read_unaligned() };
            unsafe {
                let _ = GlobalUnlock(global);
            }
            Some(effect)
        });
    Some(Files {
        paths,
        cut: effect.is_some_and(|effect| effect & MOVE != 0),
    })
}

/// Puts files on the clipboard in place of what it held. Says whether
/// it did.
pub fn write(paths: &[PathBuf], cut: bool) -> bool {
    let Some(_open) = Open::new() else {
        return false;
    };
    if unsafe { EmptyClipboard() }.is_err() {
        return false;
    }
    let put = |format: u32, bytes: &[u8]| {
        global(bytes).is_some_and(|global| {
            // Once the clipboard takes the memory, it is the clipboard's.
            let taken = unsafe { SetClipboardData(format, Some(HANDLE(global.0))) }.is_ok();
            if !taken {
                unsafe {
                    let _ = GlobalFree(Some(global));
                }
            }
            taken
        })
    };
    let effect = if cut { MOVE } else { COPY };
    put(CF_HDROP, &pack(paths)) && put(effect_format(), &effect.to_le_bytes())
}

/// Leaves the clipboard empty.
pub fn clear() {
    if let Some(_open) = Open::new() {
        unsafe {
            let _ = EmptyClipboard();
        }
    }
}

/// The names in a list of files as Windows passes it around.
fn names(list: HDROP) -> Vec<PathBuf> {
    let count = unsafe { DragQueryFileW(list, u32::MAX, None) };
    (0..count)
        .filter_map(|index| {
            let length = unsafe { DragQueryFileW(list, index, None) } as usize;
            let mut name = vec![0u16; length + 1];
            let written = unsafe { DragQueryFileW(list, index, Some(&mut name)) } as usize;
            (written > 0).then(|| PathBuf::from(OsString::from_wide(&name[..written])))
        })
        .collect()
}

/// A list of files as Windows passes it around: a header, then each name
/// ended by a zero, then one more zero.
fn pack(paths: &[PathBuf]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend(HEADER.to_le_bytes());
    // Where they were dropped, which a clipboard does not have.
    bytes.extend([0; 12]);
    // The names are wide.
    bytes.extend(1u32.to_le_bytes());
    let names = paths
        .iter()
        .flat_map(|path| path.as_os_str().encode_wide().chain([0]))
        .chain([0]);
    bytes.extend(names.flat_map(u16::to_le_bytes));
    bytes
}

/// A copy of the bytes in memory that can be handed to another program.
fn global(bytes: &[u8]) -> Option<HGLOBAL> {
    let global = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }.ok()?;
    let at = unsafe { GlobalLock(global) } as *mut u8;
    if at.is_null() {
        unsafe {
            let _ = GlobalFree(Some(global));
        }
        return None;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), at, bytes.len());
        let _ = GlobalUnlock(global);
    }
    Some(global)
}

#[cfg(test)]
mod tests {
    use super::*;

    // The clipboard itself is left alone: it belongs to whoever is at the
    // machine.
    #[test]
    fn a_packed_list_reads_back_as_the_same_names() {
        let paths = vec![
            PathBuf::from(r"C:\demo\harbour at dawn.jpg"),
            PathBuf::from(r"D:\añil\船.txt"),
            PathBuf::from(r"\\server\share\folder"),
        ];
        let list = global(&pack(&paths)).unwrap();
        assert_eq!(names(HDROP(list.0)), paths);
        unsafe {
            let _ = GlobalFree(Some(list));
        }

        let empty = global(&pack(&[])).unwrap();
        assert!(names(HDROP(empty.0)).is_empty());
        unsafe {
            let _ = GlobalFree(Some(empty));
        }
    }
}
