//! What Explorer itself has for files: the menu of its right button, with
//! all that other programs have added to it, and the drag that carries files
//! to another program. Nothing here knows about GPUI.
//!
//! Both wait on Windows for as long as the menu is open or the drag lasts,
//! so they have a thread of their own, as the dialogs of GPUI have. It stays
//! for as long as Estiba runs: what a command of the menu leaves behind,
//! such as what it put on the clipboard, lives on it.

use std::{
    cell::RefCell,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

use windows::{
    Win32::{
        Foundation::{
            DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, HINSTANCE, HWND,
            LPARAM, LRESULT, POINT, S_OK, WPARAM,
        },
        Graphics::Gdi::ClientToScreen,
        System::{
            Com::IDataObject,
            LibraryLoader::GetModuleHandleW,
            Ole::{
                DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE,
                DoDragDrop, IDropSource, IDropSource_Impl, OleInitialize,
            },
            SystemServices::{MK_LBUTTON, MK_RBUTTON, MODIFIERKEYS_FLAGS},
        },
        UI::{
            HiDpi::{
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
                SetThreadDpiAwarenessContext,
            },
            Input::KeyboardAndMouse::{GetActiveWindow, GetKeyState, VK_SHIFT},
            Shell::{
                BHID_DataObject, BHID_SFUIObject, CMF_EXTENDEDVERBS, CMF_NORMAL,
                CMIC_MASK_PTINVOKE, CMIC_MASK_SHIFT_DOWN, CMINVOKECOMMANDINFO,
                CMINVOKECOMMANDINFOEX, Common::ITEMIDLIST, IContextMenu, IContextMenu2,
                IContextMenu3, ILFree, IShellItemArray, SHCreateShellItemArrayFromIDLists,
                SHParseDisplayName,
            },
            WindowsAndMessaging::{
                CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW,
                GetCursorPos, GetForegroundWindow, GetMessageW, HMENU, MSG, PostMessageW,
                RegisterClassW, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
                SetForegroundWindow, SetWindowPos, TPM_RETURNCMD, TPM_RIGHTBUTTON,
                TrackPopupMenuEx, TranslateMessage, WM_APP, WM_DRAWITEM, WM_INITMENUPOPUP,
                WM_MEASUREITEM, WM_MENUCHAR, WM_NULL, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
            },
        },
    },
    core::{BOOL, HRESULT, Interface, PCSTR, PCWSTR, implement, w},
};

/// The first and the last number a command of the menu can have.
const FIRST: u32 = 1;
const LAST: u32 = 0x7FFF;

/// The verb of the command is given as wide text too.
const CMIC_MASK_UNICODE: u32 = 0x4000;

/// Something asked of the thread, as its window gets it.
const WM_ASK: u32 = WM_APP + 1;

enum Ask {
    Menu {
        paths: Vec<PathBuf>,
        /// Where on the screen, in its own pixels.
        at: (i32, i32),
        /// With Shift, Explorer shows the commands it keeps back.
        more: bool,
        /// The window that gets the keys back once the menu is closed.
        back: isize,
    },
    Drag(Vec<PathBuf>),
}

/// The window of the thread, once it runs. `None` when it could not start.
static HOST: OnceLock<Option<isize>> = OnceLock::new();

/// A drag that began here is on its way.
static DRAGGING: AtomicBool = AtomicBool::new(false);

fn host() -> Option<HWND> {
    let window = HOST.get_or_init(|| {
        let (tell, hear) = mpsc::channel();
        std::thread::Builder::new()
            .name("explorer".to_string())
            .spawn(move || serve(tell))
            .ok()?;
        hear.recv().ok().flatten()
    });
    window.map(|window| HWND(window as _))
}

fn ask(ask: Ask) -> bool {
    let Some(window) = host() else {
        return false;
    };
    let ask = Box::into_raw(Box::new(ask));
    let posted = unsafe { PostMessageW(Some(window), WM_ASK, WPARAM(0), LPARAM(ask as isize)) };
    if posted.is_err() {
        // SAFETY: the message never left, so the box is still this one's.
        drop(unsafe { Box::from_raw(ask) });
    }
    posted.is_ok()
}

/// The paths a menu of Explorer can be for at once: those in the folder of
/// the first. Explorer builds a menu for the files of one folder.
pub fn of_one_folder(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let folder = paths
        .first()
        .and_then(|path| path.parent().map(Path::to_path_buf));
    paths
        .into_iter()
        .filter(|path| path.parent() == folder.as_deref())
        .collect()
}

/// Opens the menu Explorer has for `paths` at a point of the window that
/// has the keys, given across and down from its corner as the window counts
/// them. Call it from the thread of the window. `false` when Windows could
/// not be asked.
pub fn show_menu(paths: Vec<PathBuf>, x: f32, y: f32) -> bool {
    let paths = of_one_folder(paths);
    if paths.is_empty() {
        return false;
    }
    let (at, back) = unsafe {
        let window = GetActiveWindow();
        let mut point = POINT::default();
        if window.is_invalid() {
            let _ = GetCursorPos(&mut point);
        } else {
            let scale = GetDpiForWindow(window).max(96) as f32 / 96.;
            point = POINT {
                x: (x * scale) as i32,
                y: (y * scale) as i32,
            };
            let _ = ClientToScreen(window, &mut point);
        }
        ((point.x, point.y), window.0 as isize)
    };
    let more = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
    ask(Ask::Menu {
        paths,
        at,
        more,
        back,
    })
}

/// Starts a drag of `paths` that other programs can take, with the button
/// of the mouse still down. `false` when one is already on its way, or
/// Windows could not be asked.
pub fn drag(paths: Vec<PathBuf>) -> bool {
    if paths.is_empty() || DRAGGING.swap(true, Ordering::AcqRel) {
        return false;
    }
    let asked = ask(Ask::Drag(paths));
    if !asked {
        DRAGGING.store(false, Ordering::Release);
    }
    asked
}

/// Whether a drag that began here is on its way.
pub fn dragging() -> bool {
    DRAGGING.load(Ordering::Acquire)
}

/// Whether Shift is down right now, whichever window has the keys.
pub fn shift_down() -> bool {
    unsafe { GetKeyState(i32::from(VK_SHIFT.0)) < 0 }
}

fn serve(tell: mpsc::Sender<Option<isize>>) {
    unsafe {
        // The points it is given are in the pixels of the screen.
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        if OleInitialize(None).is_err() {
            let _ = tell.send(None);
            return;
        }
        let instance = GetModuleHandleW(None)
            .ok()
            .map(|module| HINSTANCE(module.0));
        let class = w!("EstibaExplorerHost");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(host_proc),
            hInstance: instance.unwrap_or_default(),
            lpszClassName: class,
            ..Default::default()
        });
        // Never shown. A menu needs a window that can have the keys, to
        // close when the user clicks elsewhere.
        let window = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class,
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            instance,
            None,
        );
        let Ok(window) = window else {
            let _ = tell.send(None);
            return;
        };
        let _ = tell.send(Some(window.0 as isize));
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

thread_local! {
    /// The menu that is open, which draws some of its own rows.
    static OPEN: RefCell<Option<IContextMenu>> = const { RefCell::new(None) };
}

unsafe extern "system" fn host_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_ASK => {
            // SAFETY: `ask` boxed it and posted it once.
            let ask = unsafe { Box::from_raw(lparam.0 as *mut Ask) };
            match *ask {
                Ask::Menu {
                    paths,
                    at,
                    more,
                    back,
                } => {
                    let _ = unsafe { menu(window, &paths, at, more, HWND(back as _)) };
                }
                Ask::Drag(paths) => {
                    let _ = unsafe { drag_out(&paths) };
                    DRAGGING.store(false, Ordering::Release);
                }
            }
            LRESULT(0)
        }
        WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR => {
            let open = OPEN.with(|open| open.borrow().clone());
            let Some(open) = open else {
                return unsafe { DefWindowProcW(window, message, wparam, lparam) };
            };
            if let Ok(third) = open.cast::<IContextMenu3>() {
                let mut result = LRESULT(0);
                let _ = unsafe { third.HandleMenuMsg2(message, wparam, lparam, Some(&mut result)) };
                return result;
            }
            if let Ok(second) = open.cast::<IContextMenu2>() {
                let _ = unsafe { second.HandleMenuMsg(message, wparam, lparam) };
            }
            LRESULT(if message == WM_INITMENUPOPUP { 0 } else { 1 })
        }
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

/// Paths as Explorer knows them, freed when this goes.
struct Items(Vec<*mut ITEMIDLIST>);

impl Items {
    fn of(paths: &[PathBuf]) -> windows::core::Result<Self> {
        let mut items = Items(Vec::with_capacity(paths.len()));
        for path in paths {
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            let mut item = std::ptr::null_mut();
            unsafe { SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut item, 0, None)? };
            items.0.push(item);
        }
        Ok(items)
    }

    fn array(&self) -> windows::core::Result<IShellItemArray> {
        let items: Vec<*const ITEMIDLIST> = self.0.iter().map(|item| item.cast_const()).collect();
        unsafe { SHCreateShellItemArrayFromIDLists(&items) }
    }
}

impl Drop for Items {
    fn drop(&mut self) {
        for item in &self.0 {
            unsafe { ILFree(Some(item.cast_const())) };
        }
    }
}

/// The menu Explorer has for `paths`, filled into `popup`.
unsafe fn fill(paths: &[PathBuf], popup: HMENU, more: bool) -> windows::core::Result<IContextMenu> {
    let items = Items::of(paths)?;
    let menu: IContextMenu = unsafe { items.array()?.BindToHandler(None, &BHID_SFUIObject)? };
    let flags = CMF_NORMAL | if more { CMF_EXTENDEDVERBS } else { 0 };
    unsafe { menu.QueryContextMenu(popup, 0, FIRST, LAST, flags).ok()? };
    Ok(menu)
}

unsafe fn menu(
    owner: HWND,
    paths: &[PathBuf],
    at: (i32, i32),
    more: bool,
    back: HWND,
) -> windows::core::Result<()> {
    unsafe {
        let popup = CreatePopupMenu()?;
        let filled = fill(paths, popup, more);
        let Ok(menu) = filled else {
            let _ = DestroyMenu(popup);
            return filled.map(|_| ());
        };
        // What a command opens, it opens around here.
        let _ = SetWindowPos(
            owner,
            None,
            at.0,
            at.1,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
        );
        OPEN.with(|open| open.replace(Some(menu.clone())));
        let _ = SetForegroundWindow(owner);
        let chosen = TrackPopupMenuEx(
            popup,
            (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
            at.0,
            at.1,
            owner,
            None,
        )
        .0 as u32;
        OPEN.with(|open| open.take());
        let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
        let invoked = if (FIRST..=LAST).contains(&chosen) {
            let verb = (chosen - FIRST) as usize;
            let command = CMINVOKECOMMANDINFOEX {
                cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                fMask: CMIC_MASK_UNICODE
                    | CMIC_MASK_PTINVOKE
                    | if more { CMIC_MASK_SHIFT_DOWN } else { 0 },
                hwnd: owner,
                // A number in place of a name, as the menu numbered it.
                lpVerb: PCSTR(verb as *const u8),
                lpVerbW: PCWSTR(verb as *const u16),
                nShow: SW_SHOWNORMAL.0,
                ptInvoke: POINT { x: at.0, y: at.1 },
                ..Default::default()
            };
            menu.InvokeCommand((&raw const command).cast::<CMINVOKECOMMANDINFO>())
        } else {
            Ok(())
        };
        let _ = DestroyMenu(popup);
        // A command that opened nothing leaves the keys with a window
        // nobody sees: they go back to where they were.
        if GetForegroundWindow() == owner && !back.is_invalid() {
            let _ = SetForegroundWindow(back);
        }
        invoked
    }
}

/// Says when a drag ends: on Esc it is called off, and when the button
/// that began it goes up the files are dropped.
#[implement(IDropSource)]
struct Source;

impl IDropSource_Impl for Source_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() {
            DRAGDROP_S_CANCEL
        } else if keys.0 & (MK_LBUTTON.0 | MK_RBUTTON.0) == 0 {
            DRAGDROP_S_DROP
        } else {
            S_OK
        }
    }

    fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// What a drag of `paths` carries: what Explorer itself would hand over.
unsafe fn carried(paths: &[PathBuf]) -> windows::core::Result<IDataObject> {
    let items = Items::of(paths)?;
    unsafe { items.array()?.BindToHandler(None, &BHID_DataObject) }
}

unsafe fn drag_out(paths: &[PathBuf]) -> windows::core::Result<()> {
    unsafe {
        let data = carried(paths)?;
        let source: IDropSource = Source.into();
        let mut done = DROPEFFECT_NONE;
        DoDragDrop(
            &data,
            &source,
            DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK,
            &mut done,
        )
        .ok()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use windows::Win32::{
        System::{
            Com::{DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL},
            Ole::{CF_HDROP, OleUninitialize, ReleaseStgMedium},
        },
        UI::{
            Shell::{DragQueryFileW, HDROP},
            WindowsAndMessaging::GetMenuItemCount,
        },
    };

    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("estiba-explorer-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("below")).unwrap();
        fs::write(dir.join("one.txt"), b"one").unwrap();
        fs::write(dir.join("two.txt"), b"two").unwrap();
        fs::write(dir.join("below").join("three.txt"), b"three").unwrap();
        dir
    }

    #[test]
    fn a_menu_is_for_the_files_of_one_folder() {
        let dir = PathBuf::from(r"C:\hold");
        let paths = vec![
            dir.join("one.txt"),
            dir.join("below").join("three.txt"),
            dir.join("two.txt"),
        ];
        assert_eq!(
            of_one_folder(paths),
            [dir.join("one.txt"), dir.join("two.txt")]
        );
        assert!(of_one_folder(Vec::new()).is_empty());
    }

    #[test]
    fn a_drag_carries_the_files_as_explorer_names_them() {
        let dir = scratch("drag");
        let paths = [dir.join("one.txt"), dir.join("below").join("three.txt")];
        unsafe {
            OleInitialize(None).unwrap();
            {
                let data = carried(&paths).unwrap();
                let wanted = FORMATETC {
                    cfFormat: CF_HDROP.0,
                    ptd: std::ptr::null_mut(),
                    dwAspect: DVASPECT_CONTENT.0,
                    lindex: -1,
                    tymed: TYMED_HGLOBAL.0 as u32,
                };
                let mut held = data.GetData(&wanted).unwrap();
                let drop = HDROP(held.u.hGlobal.0);
                let count = DragQueryFileW(drop, u32::MAX, None);
                let names: Vec<PathBuf> = (0..count)
                    .map(|index| {
                        let mut name = [0u16; 600];
                        let length = DragQueryFileW(drop, index, Some(&mut name)) as usize;
                        PathBuf::from(String::from_utf16_lossy(&name[..length]))
                    })
                    .collect();
                ReleaseStgMedium(&mut held);
                // Windows may hand the test a folder by its short name, and
                // Explorer names files by their long one.
                let whole = |paths: &[PathBuf]| -> Vec<PathBuf> {
                    paths
                        .iter()
                        .map(|path| path.canonicalize().unwrap())
                        .collect()
                };
                assert_eq!(whole(&names), whole(&paths));
                assert!(carried(&[dir.join("missing.txt")]).is_err());
            }
            OleUninitialize();
        }
        fs::remove_dir_all(dir).unwrap();
    }

    /// As far as a menu goes without being shown: Explorer fills it.
    #[test]
    fn explorer_fills_a_menu_for_files() {
        let dir = scratch("menu");
        unsafe {
            OleInitialize(None).unwrap();
            let popup = CreatePopupMenu().unwrap();
            {
                let paths = [dir.join("one.txt"), dir.join("two.txt")];
                let menu = fill(&paths, popup, false);
                assert!(menu.is_ok(), "{:?}", menu.err());
                assert!(GetMenuItemCount(Some(popup)) > 0);
            }
            DestroyMenu(popup).unwrap();
            OleUninitialize();
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
