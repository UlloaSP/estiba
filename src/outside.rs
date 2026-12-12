//! What Windows itself does with a file when Estiba asks: the sheet of its
//! properties, the choice of the program that opens it, and a terminal in a
//! folder. Each of them is a window of Windows' own, asked for away from the
//! thread Estiba draws on, so the caller never waits for it. Nothing here
//! knows about GPUI.

use std::{
    io,
    os::windows::{ffi::OsStrExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
    sync::{Mutex, OnceLock, mpsc},
};

use windows::{
    Win32::{
        Foundation::{LPARAM, WPARAM},
        System::{
            Com::{
                COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
                IDataObject,
            },
            Threading::GetCurrentThreadId,
        },
        UI::{
            Shell::{
                Common::ITEMIDLIST, FOLDERID_ComputerFolder, ILCreateFromPathW, ILFindChild,
                ILFree, OAIF_EXEC, OPENASINFO, SEE_MASK_INVOKEIDLIST, SHCreateDataObject,
                SHELLEXECUTEINFOW, SHGetKnownFolderIDList, SHMultiFileProperties, SHOpenWithDialog,
                ShellExecuteExW,
            },
            WindowsAndMessaging::{
                DispatchMessageW, GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW,
                SW_SHOW, TranslateMessage, WM_APP,
            },
        },
    },
    core::{PCWSTR, w},
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The paths as text for the clipboard, one to a line.
pub fn as_text(paths: &[PathBuf]) -> String {
    let lines: Vec<String> = paths
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    lines.join("\r\n")
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// Runs `work` on a thread of its own that Windows can open windows from.
fn on_a_thread(work: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        work();
        if com.is_ok() {
            CoUninitialize();
        }
    });
}

/// The files whose properties were asked for and are not on show yet.
static ASKED: Mutex<Vec<Vec<PathBuf>>> = Mutex::new(Vec::new());
/// The thread that shows the sheets, once there is one.
static SHEETS: OnceLock<u32> = OnceLock::new();

/// Shows the properties Windows has for these files, in one sheet when there
/// are several.
///
/// A sheet lives on a thread Windows starts for it, and for as long as it is
/// open it asks the thread that called for it which files it is about. So
/// one thread calls for every sheet, and stays to answer until Estiba ends.
pub fn properties(paths: Vec<PathBuf>) {
    if paths.is_empty() {
        return;
    }
    if let Ok(mut asked) = ASKED.lock() {
        asked.push(paths);
    }
    let thread = *SHEETS.get_or_init(|| {
        let (started, starting) = mpsc::channel();
        std::thread::spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            let mut message = MSG::default();
            // A thread has no queue to post to until it looks at it.
            let _ = PeekMessageW(&mut message, None, WM_APP, WM_APP, PM_NOREMOVE);
            let _ = started.send(GetCurrentThreadId());
            while GetMessageW(&mut message, None, 0, 0).as_bool() {
                if message.hwnd.is_invalid() && message.message == WM_APP {
                    let asked = ASKED.lock().map(|mut asked| std::mem::take(&mut *asked));
                    for paths in asked.unwrap_or_default() {
                        show_properties(&paths);
                    }
                } else {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        });
        starting.recv().unwrap_or(0)
    });
    unsafe {
        let _ = PostThreadMessageW(thread, WM_APP, WPARAM(0), LPARAM(0));
    }
}

unsafe fn show_properties(paths: &[PathBuf]) {
    unsafe {
        if let [one] = paths {
            let file = wide(one);
            let mut asked = SHELLEXECUTEINFOW {
                cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: SEE_MASK_INVOKEIDLIST,
                lpVerb: w!("properties"),
                lpFile: PCWSTR(file.as_ptr()),
                nShow: SW_SHOW.0,
                ..Default::default()
            };
            let _ = ShellExecuteExW(&mut asked);
            return;
        }
        // Windows takes several files as a folder and what is in it, and the
        // one folder every file on a drive is in is This PC.
        let Ok(drives) = SHGetKnownFolderIDList(&FOLDERID_ComputerFolder, 0, None) else {
            return;
        };
        let ids: Vec<*mut ITEMIDLIST> = paths
            .iter()
            .map(|path| ILCreateFromPathW(PCWSTR(wide(path).as_ptr())))
            .filter(|id| !id.is_null())
            .collect();
        // One that is no longer there, or is not on a drive, is left out.
        let below: Vec<*const ITEMIDLIST> = ids
            .iter()
            .map(|&id| ILFindChild(drives, id) as *const ITEMIDLIST)
            .filter(|id| !id.is_null())
            .collect();
        if !below.is_empty() {
            let data: windows::core::Result<IDataObject> =
                SHCreateDataObject(Some(drives), Some(&below), None::<&IDataObject>);
            if let Ok(data) = data {
                let _ = SHMultiFileProperties(&data, 0);
            }
        }
        for id in ids {
            ILFree(Some(id));
        }
        ILFree(Some(drives));
    }
}

/// Asks which program should open a file, and opens it with the one chosen.
pub fn open_with(path: PathBuf) {
    on_a_thread(move || unsafe {
        let file = wide(&path);
        let asked = OPENASINFO {
            pcszFile: PCWSTR(file.as_ptr()),
            pcszClass: PCWSTR::null(),
            oaifInFlags: OAIF_EXEC,
        };
        let _ = SHOpenWithDialog(None, &asked);
    });
}

/// The program a terminal starts as, for a folder: Windows Terminal where
/// it is installed, and the command prompt otherwise.
///
/// The folder is handed over as the one the program starts in, never as
/// text: `;` and `&` are legal in the name of a folder, and each of the two
/// programs reads one of them as the start of another command.
fn terminal_command(dir: &Path, with_terminal: bool) -> Command {
    let mut command = if with_terminal {
        let mut command = Command::new("wt.exe");
        command.args(["-d", "."]);
        command
    } else {
        let mut command = Command::new("cmd.exe");
        command
            .args(["/c", "start", "", "cmd.exe"])
            .creation_flags(CREATE_NO_WINDOW);
        command
    };
    command.current_dir(dir);
    command
}

/// Opens a terminal in a folder.
pub fn terminal(dir: &Path) -> io::Result<()> {
    if terminal_command(dir, true).spawn().is_ok() {
        return Ok(());
    }
    terminal_command(dir, false).spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_copied_one_to_a_line() {
        let paths = [PathBuf::from(r"C:\a b\one.txt"), PathBuf::from(r"D:\two")];
        assert_eq!(as_text(&paths), "C:\\a b\\one.txt\r\nD:\\two");
        assert_eq!(as_text(&paths[..1]), r"C:\a b\one.txt");
    }

    #[test]
    fn a_terminal_is_never_told_the_folder_as_text() {
        let dir = Path::new(r"C:\some where; calc & more");
        for with_terminal in [true, false] {
            let command = terminal_command(dir, with_terminal);
            assert_eq!(command.get_current_dir(), Some(dir));
            assert!(
                command
                    .get_args()
                    .all(|told| !told.to_string_lossy().contains("calc"))
            );
        }
        assert_eq!(terminal_command(dir, true).get_program(), "wt.exe");
        assert_eq!(terminal_command(dir, false).get_program(), "cmd.exe");
    }
}
