//! One running copy of Estiba.
//!
//! The first copy listens on a named pipe. A copy started later writes the
//! folder it was asked to open to that pipe and leaves. The pipe is named
//! after the exe and the folder its settings are in, so the Estiba of another
//! person on the computer, or a build with settings of its own, is a copy of
//! its own.

use std::{
    ffi::OsString,
    fs::OpenOptions,
    future::poll_fn,
    io::Write,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    task::{Poll, Waker},
    time::Duration,
};

use windows::{
    Win32::{
        Foundation::{ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE},
        Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND, ReadFile},
        System::Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
            PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
        },
        UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow},
    },
    core::PCWSTR,
};

/// The longest path Windows takes, in bytes of UTF-16.
const LONGEST: usize = 2 * 32_768;
const PAUSE: Duration = Duration::from_millis(50);
/// How long a copy waits for the pipe of one that is answering another, or
/// that is leaving.
const TRIES: usize = 100;

/// What a copy started later was asked to open. Without a folder, it only
/// asks the first copy to come to the front.
pub type Asked = Option<PathBuf>;

pub enum Start {
    /// No other copy is running: this one listens for the next.
    First(Listener),
    /// Another copy took the folder. This one has nothing left to do.
    Handed,
    /// The pipe could not be had, so this copy runs without one.
    Alone,
}

/// Finds the copy that is running, or becomes it. `taking_over` is for a copy
/// started by one that is about to leave, as after an update: it waits for
/// the pipe instead of writing to it.
pub fn start(exe: &Path, settings: &Path, asked: Option<&Path>, taking_over: bool) -> Start {
    let name = pipe_name(exe, settings);
    for _ in 0..TRIES {
        if !taking_over {
            match hand(&name, asked) {
                Hand::Taken => return Start::Handed,
                Hand::Busy => {
                    std::thread::sleep(PAUSE);
                    continue;
                }
                Hand::Nobody => {}
            }
        }
        if let Some(listener) = Listener::open(&name) {
            return Start::First(listener);
        }
        std::thread::sleep(PAUSE);
    }
    Start::Alone
}

fn pipe_name(exe: &Path, settings: &Path) -> String {
    // FNV-1a: the name has to be the same in every build, which the hasher
    // of the standard library does not promise.
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for path in [exe, settings] {
        for unit in path.to_string_lossy().to_lowercase().encode_utf16() {
            hash = (hash ^ u64::from(unit)).wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash = (hash ^ 0xffff).wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!(r"\\.\pipe\estiba-{hash:016x}")
}

enum Hand {
    Taken,
    Busy,
    Nobody,
}

fn hand(name: &str, asked: Option<&Path>) -> Hand {
    let mut pipe = match OpenOptions::new().write(true).open(name) {
        Ok(pipe) => pipe,
        Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) => return Hand::Busy,
        Err(_) => return Hand::Nobody,
    };
    // Windows lets a program come to the front only when the one in front
    // allows it, and this copy is the one the user just started.
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    let bytes: Vec<u8> = asked
        .map(|folder| {
            folder
                .as_os_str()
                .encode_wide()
                .flat_map(u16::to_le_bytes)
                .collect()
        })
        .unwrap_or_default();
    // A copy that took the connection comes to the front whatever arrives.
    let _ = pipe.write_all(&bytes);
    Hand::Taken
}

fn read_asked(bytes: &[u8]) -> Asked {
    let (pairs, _) = bytes.as_chunks::<2>();
    let units: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
    (!units.is_empty()).then(|| PathBuf::from(OsString::from_wide(&units)))
}

#[derive(Default)]
struct State {
    asked: Vec<Asked>,
    waker: Option<Waker>,
}

struct Pipe(HANDLE);

// A handle is a number that any thread may use.
unsafe impl Send for Pipe {}

/// The side of the first copy: what the later ones asked for, in order.
pub struct Listener(Arc<Mutex<State>>);

impl Listener {
    fn open(name: &str) -> Option<Self> {
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let handle = unsafe {
            CreateNamedPipeW(
                PCWSTR(wide.as_ptr()),
                PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                0,
                4096,
                0,
                None,
            )
        };
        if handle.is_invalid() {
            return None;
        }
        let pipe = Pipe(handle);
        let state = Arc::new(Mutex::new(State::default()));
        let heard = state.clone();
        // The pipe closes with the process, which is when the next copy may
        // have it.
        std::thread::spawn(move || {
            let pipe = pipe;
            loop {
                // A copy may have connected before this call, and may have
                // written and left too. What it wrote is still there to read.
                let connected = unsafe { ConnectNamedPipe(pipe.0, None) };
                if let Err(error) = connected
                    && error.code() != ERROR_PIPE_CONNECTED.to_hresult()
                    && error.code() != ERROR_NO_DATA.to_hresult()
                {
                    unsafe {
                        let _ = DisconnectNamedPipe(pipe.0);
                    }
                    std::thread::sleep(PAUSE);
                    continue;
                }
                let asked = read_asked(&read_all(pipe.0));
                unsafe {
                    let _ = DisconnectNamedPipe(pipe.0);
                }
                let waker = {
                    let mut state = heard.lock().unwrap();
                    state.asked.push(asked);
                    state.waker.take()
                };
                if let Some(waker) = waker {
                    waker.wake();
                }
            }
        });
        Some(Self(state))
    }

    /// Waits for the next copy to be started.
    pub async fn next(&self) -> Asked {
        poll_fn(|cx| {
            // The waker goes in before the look, under the same lock the
            // thread takes to add, so nothing is added unseen in between.
            let mut state = self.0.lock().unwrap();
            if state.asked.is_empty() {
                state.waker = Some(cx.waker().clone());
                Poll::Pending
            } else {
                Poll::Ready(state.asked.remove(0))
            }
        })
        .await
    }
}

/// Everything one copy wrote, up to the longest path there is.
fn read_all(pipe: HANDLE) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 4096];
    while bytes.len() < LONGEST {
        let mut read = 0u32;
        let done = unsafe { ReadFile(pipe, Some(&mut buffer), Some(&mut read), None) };
        if done.is_err() || read == 0 {
            break;
        }
        bytes.extend_from_slice(&buffer[..read as usize]);
    }
    bytes
}

#[cfg(test)]
mod tests {
    use std::future::Future;

    use super::*;

    fn heard(listener: &Listener) -> Asked {
        let mut next = std::pin::pin!(listener.next());
        let mut cx = std::task::Context::from_waker(Waker::noop());
        for _ in 0..TRIES {
            if let Poll::Ready(asked) = next.as_mut().poll(&mut cx) {
                return asked;
            }
            std::thread::sleep(PAUSE);
        }
        panic!("nothing arrived");
    }

    #[test]
    fn a_later_copy_hands_its_folder_to_the_first() {
        let exe = PathBuf::from(format!(r"C:\test\estiba-{}.exe", std::process::id()));
        let settings = Path::new(r"C:\test\settings");
        let Start::First(listener) = start(&exe, settings, None, false) else {
            panic!("the first copy did not get the pipe");
        };

        let folder = Path::new(r"D:\Fotos de la niña\2024");
        assert!(matches!(
            start(&exe, settings, Some(folder), false),
            Start::Handed
        ));
        assert_eq!(heard(&listener).as_deref(), Some(folder));

        assert!(matches!(start(&exe, settings, None, false), Start::Handed));
        assert_eq!(heard(&listener), None);

        // Other settings, or another exe, are a copy of their own.
        assert!(matches!(
            start(&exe, Path::new(r"C:\test\other"), Some(folder), false),
            Start::First(_)
        ));
    }
}
