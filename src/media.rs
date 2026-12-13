//! Audio and video through what Windows already ships: the Media Foundation
//! engine plays, the property system reads the tags, and the shell gives the
//! cover. Nothing here knows about GPUI.
//!
//! A [`Player`] owns one thread. The thread owns the engine, takes commands
//! over a channel and leaves what it knows in a shared [`State`], so asking a
//! player anything never waits for the disk or for a decoder.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{PROPERTYKEY, RECT, S_OK, SIZE},
        Graphics::{
            Gdi::{
                BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC,
                GetDIBits, ReleaseDC,
            },
            Imaging::{
                CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICBitmap,
                IWICImagingFactory, WICBitmapCacheOnLoad, WICBitmapLockRead, WICRect,
            },
        },
        Media::MediaFoundation::{
            CLSID_MFMediaEngineClassFactory, IMF2DBuffer, IMFMediaBuffer, IMFMediaEngine,
            IMFMediaEngineClassFactory, IMFMediaEngineNotify, IMFMediaEngineNotify_Impl,
            IMFSourceReader, MF_MEDIA_ENGINE_CALLBACK, MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT,
            MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
            MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE,
            MF_PD_DURATION, MF_SOURCE_READER_ALL_STREAMS,
            MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_AUDIO_STREAM,
            MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READER_MEDIASOURCE,
            MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED, MF_SOURCE_READERF_ENDOFSTREAM, MF_VERSION,
            MFAudioFormat_PCM, MFCreateAttributes, MFCreateMediaType, MFCreateSourceReaderFromURL,
            MFMediaType_Audio, MFMediaType_Video, MFSTARTUP_FULL, MFShutdown, MFStartup,
            MFVideoFormat_RGB32,
        },
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, CoUninitialize,
                StructuredStorage::{
                    PROPVARIANT, PropVariantToInt64WithDefault, PropVariantToStringAlloc,
                    PropVariantToUInt32WithDefault,
                },
            },
            LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
        },
        UI::Shell::{
            IShellItemImageFactory,
            PropertiesSystem::{GPS_DEFAULT, IPropertyStore, SHGetPropertyStoreFromParsingName},
            SHCreateItemFromParsingName, SIIGBF_THUMBNAILONLY,
        },
    },
    core::{BSTR, GUID, HSTRING, Interface, implement, w},
};

use crate::lang::{en, t, tf};

/// The widest and tallest a video frame is handed over. Larger video is
/// scaled down by the engine, which is cheaper than moving every pixel.
const FRAME_BOX: (u32, u32) = (1280, 720);
/// How long a file has to stay under the cursor before anything is opened.
const SETTLE: Duration = Duration::from_millis(140);
/// How many peaks a waveform has, whatever the length of the file.
pub const WAVEFORM_PEAKS: usize = 600;
/// Above this length the waveform is sampled instead of decoded whole.
const DECODE_WHOLE_UP_TO: f64 = 20. * 60.;
const COVER_SIDE: i32 = 256;
const RELEASE_WAIT: Duration = Duration::from_millis(1500);
/// How far into a video its still picture is taken, in seconds.
const POSTER_AT_MOST: f64 = 10.;
/// How many frames are read past on the way to the one asked for, where a
/// video has its key frames far apart.
const SEEK_READS_AT_MOST: usize = 300;

/// Pixels as GPUI wants them: four bytes each, blue first, rows top to bottom.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

#[derive(Clone, Default, PartialEq)]
pub struct Tags {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub year: u32,
    pub genre: String,
    /// Bits per second.
    pub bit_rate: u32,
    /// Hertz.
    pub sample_rate: u32,
    pub channels: u32,
    pub frame_size: Option<(u32, u32)>,
    /// Frames per second.
    pub frame_rate: f32,
    /// What the picture and the sound are packed with, by the names people
    /// use: "H.264", "AAC". Empty when Windows does not say.
    pub video_codec: String,
    pub audio_codec: String,
}

#[derive(Clone, Default)]
pub struct State {
    /// The engine knows the length and the size. Until then nothing can play.
    pub loaded: bool,
    /// Why the file cannot be played, in words for the user.
    pub failed: Option<&'static str>,
    /// Why a video plays without its sound, in words for the user.
    pub silent: Option<&'static str>,
    pub duration: f64,
    pub position: f64,
    pub playing: bool,
    pub seeking: bool,
    pub ended: bool,
    pub volume: f64,
    pub has_video: bool,
    pub tags: Tags,
    /// Peaks from 0 to 1, oldest first. Empty until the first ones are in.
    pub waveform: Arc<Vec<f32>>,
    /// How many of the peaks are final.
    pub waveform_filled: usize,
    pub waveform_done: bool,
}

impl State {
    /// Whether the state can still change without a command from the user.
    pub fn busy(&self) -> bool {
        self.failed.is_none()
            && (!self.loaded || self.playing || self.seeking || !self.waveform_done)
    }
}

#[derive(Default)]
struct Shared {
    state: State,
    frame: Option<Frame>,
    cover: Option<Frame>,
}

enum Message {
    Play,
    Pause,
    Seek(f64),
    Volume(f64),
    Close,
    /// Something happened in the engine: one of `MF_MEDIA_ENGINE_EVENT_*`.
    Engine(u32),
}

pub struct Player {
    messages: Sender<Message>,
    shared: Arc<Mutex<Shared>>,
    cancel: Arc<AtomicBool>,
    /// Disconnects when the last thread that may hold the file has ended.
    gone: Receiver<()>,
}

impl Player {
    /// Starts opening `path`. Nothing plays until [`Player::play`].
    pub fn open(path: PathBuf, volume: f64, with_waveform: bool) -> Self {
        let (messages, inbox) = mpsc::channel();
        let shared = Arc::new(Mutex::new(Shared {
            state: State {
                volume,
                waveform_done: !with_waveform,
                ..State::default()
            },
            ..Shared::default()
        }));
        let cancel = Arc::new(AtomicBool::new(false));
        let (alive, gone) = mpsc::channel();
        let thread = Thread {
            alive,
            path,
            inbox,
            notify: messages.clone(),
            shared: shared.clone(),
            cancel: cancel.clone(),
            with_waveform,
        };
        std::thread::spawn(move || thread.run());
        Self {
            messages,
            shared,
            cancel,
            gone,
        }
    }

    /// Closes the file and waits, briefly, until Windows has let go of it.
    /// Deleting, moving or renaming a file that is still open fails.
    pub fn release(self) {
        self.cancel.store(true, Ordering::Relaxed);
        let _ = self.messages.send(Message::Close);
        let _ = self.gone.recv_timeout(RELEASE_WAIT);
    }

    pub fn state(&self) -> State {
        lock(&self.shared).state.clone()
    }

    /// The newest video frame, once. `None` when nothing new was decoded.
    pub fn take_frame(&self) -> Option<Frame> {
        lock(&self.shared).frame.take()
    }

    /// The cover of an audio file, once.
    pub fn take_cover(&self) -> Option<Frame> {
        lock(&self.shared).cover.take()
    }

    pub fn play(&self) {
        let _ = self.messages.send(Message::Play);
    }

    pub fn pause(&self) {
        let _ = self.messages.send(Message::Pause);
    }

    pub fn seek(&self, seconds: f64) {
        let _ = self.messages.send(Message::Seek(seconds));
    }

    pub fn set_volume(&self, volume: f64) {
        let _ = self.messages.send(Message::Volume(volume));
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        let _ = self.messages.send(Message::Close);
    }
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Windows N and some server editions come without Media Foundation. Its
/// DLLs are delay-loaded (see `build.rs`), so asking first is what keeps a
/// missing one from taking the app down.
fn available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| unsafe {
        [w!("mfplat.dll"), w!("mfreadwrite.dll")]
            .into_iter()
            .all(|library| LoadLibraryExW(library, None, LOAD_LIBRARY_SEARCH_SYSTEM32).is_ok())
    })
}

/// The events after which a paused video shows another frame: the data is
/// loaded (11), a seek has ended (17), the first frame is ready (1009).
const STILL_PICTURE_CHANGED: [u32; 3] = [11, 17, 1009];

const NO_MEDIA_FOUNDATION: &str = en!("This edition of Windows has no media support installed.");
const CANNOT_PLAY: &str = en!("Windows cannot play this file.");
const NO_SOUND: &str = en!("No sound: Windows has no decoder for it.");

#[implement(IMFMediaEngineNotify)]
struct Notify(Sender<Message>);

impl IMFMediaEngineNotify_Impl for Notify_Impl {
    fn EventNotify(&self, event: u32, _param1: usize, _param2: u32) -> windows::core::Result<()> {
        let _ = self.0.send(Message::Engine(event));
        Ok(())
    }
}

struct Thread {
    alive: Sender<()>,
    path: PathBuf,
    inbox: Receiver<Message>,
    notify: Sender<Message>,
    shared: Arc<Mutex<Shared>>,
    cancel: Arc<AtomicBool>,
    with_waveform: bool,
}

impl Thread {
    fn run(self) {
        // A cursor that is only passing by closes the player before this ends.
        match self.inbox.recv_timeout(SETTLE) {
            Err(RecvTimeoutError::Timeout) => {}
            _ => return,
        }
        if !available() {
            lock(&self.shared).state.failed = Some(t(NO_MEDIA_FOUNDATION));
            return;
        }
        unsafe {
            if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
                lock(&self.shared).state.failed = Some(t(CANNOT_PLAY));
                return;
            }
            if MFStartup(MF_VERSION, MFSTARTUP_FULL).is_ok() {
                // The engine plays a file whole or not at all: sound that
                // Windows has no decoder for takes the picture with it. What
                // the engine gives up on gets a second look for its picture.
                if self.play_until_closed().is_err()
                    && let Err(why) = self.show_pictures_only()
                {
                    let mut shared = lock(&self.shared);
                    shared.state.failed = Some(why);
                    shared.state.playing = false;
                }
                let _ = MFShutdown();
            } else {
                lock(&self.shared).state.failed = Some(t(NO_MEDIA_FOUNDATION));
            }
            CoUninitialize();
        }
    }

    unsafe fn play_until_closed(&self) -> windows::core::Result<()> {
        unsafe {
            let factory: IMFMediaEngineClassFactory =
                CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 2)?;
            let attributes = attributes.ok_or_else(windows::core::Error::empty)?;
            let notify: IMFMediaEngineNotify = Notify(self.notify.clone()).into();
            attributes.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)?;
            // DXGI_FORMAT_B8G8R8A8_UNORM.
            attributes.SetUINT32(&MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, 87)?;
            let engine = factory.CreateInstance(0, &attributes)?;
            let closed = self.drive(&engine);
            let _ = engine.Shutdown();
            closed
        }
    }

    unsafe fn drive(&self, engine: &IMFMediaEngine) -> windows::core::Result<()> {
        unsafe {
            let volume = lock(&self.shared).state.volume;
            engine.SetVolume(volume)?;
            engine.SetSource(&BSTR::from(self.path.to_string_lossy().as_ref()))?;

            let tags = read_tags(&self.path);
            lock(&self.shared).state.tags = tags;

            let mut extras_started = false;
            let mut surface: Option<Surface> = None;
            let mut frame_waiting = false;
            let mut wanted_seek: Option<f64> = None;
            let mut has_video = false;
            // A paused engine shows nothing until it is moved, and the very
            // first frame of a video is often black. So a video opens a
            // little way in, and goes back to the start when it is played.
            let mut poster: Option<f64> = None;

            let mut playing = false;
            // A second look shortly after a still picture changes, for the
            // decoders that hand the frame over a moment after saying so.
            let mut look_again: Option<Instant> = None;

            loop {
                let wait = if has_video && playing {
                    Duration::from_millis(8)
                } else {
                    Duration::from_millis(40)
                };
                match self.inbox.recv_timeout(wait) {
                    Ok(Message::Play) => {
                        if poster.take().is_some() && wanted_seek.is_none() {
                            let _ = engine.SetCurrentTime(0.);
                        }
                        let _ = engine.Play();
                    }
                    Ok(Message::Pause) => {
                        let _ = engine.Pause();
                    }
                    Ok(Message::Seek(seconds)) => {
                        poster = None;
                        wanted_seek = Some(seconds);
                    }
                    Ok(Message::Volume(volume)) => {
                        let _ = engine.SetVolume(volume.clamp(0., 1.));
                        lock(&self.shared).state.volume = volume.clamp(0., 1.);
                    }
                    Ok(Message::Engine(event)) => {
                        if STILL_PICTURE_CHANGED.contains(&event) {
                            frame_waiting = true;
                            look_again = Some(Instant::now() + Duration::from_millis(150));
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Ok(Message::Close) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
                }

                if let Ok(error) = engine.GetError() {
                    let _ = error;
                    return Err(windows::core::Error::empty());
                }
                let loaded = engine.GetReadyState() >= 1;
                let duration = engine.GetDuration();
                let duration = if duration.is_finite() { duration } else { 0. };

                // One seek at a time: a drag along the track asks for many,
                // and only the newest one matters.
                if loaded
                    && !engine.IsSeeking().as_bool()
                    && let Some(seconds) = wanted_seek.take()
                {
                    let _ = engine.SetCurrentTime(seconds.clamp(0., duration));
                }

                if loaded && !extras_started {
                    extras_started = true;
                    has_video = engine.HasVideo().as_bool();
                    self.start_extras(has_video);
                    if has_video {
                        let at = (duration / 4.).min(POSTER_AT_MOST);
                        poster = Some(at);
                        let _ = engine.SetCurrentTime(at);
                    }
                }

                if has_video {
                    // The wrapper cannot tell "a new frame" (S_OK) from "the
                    // same one as before" (S_FALSE), so this asks directly.
                    let mut time = 0i64;
                    let answer = (Interface::vtable(engine).OnVideoStreamTick)(
                        Interface::as_raw(engine),
                        &mut time,
                    );
                    frame_waiting |= answer == S_OK;
                    if look_again.is_some_and(|at| Instant::now() >= at) {
                        look_again = None;
                        frame_waiting = true;
                    }
                    if frame_waiting {
                        if surface.is_none() {
                            surface = Surface::for_video(engine);
                        }
                        if let Some(surface) = &surface
                            && let Some(frame) = surface.grab(engine)
                        {
                            frame_waiting = false;
                            lock(&self.shared).frame = Some(frame);
                        }
                    }
                }

                let mut shared = lock(&self.shared);
                let state = &mut shared.state;
                state.loaded = loaded;
                state.duration = duration;
                state.position = match (poster, wanted_seek) {
                    (Some(_), _) => 0.,
                    (None, Some(seconds)) => seconds,
                    (None, None) => engine.GetCurrentTime(),
                };
                state.seeking = engine.IsSeeking().as_bool() || wanted_seek.is_some();
                state.ended = engine.IsEnded().as_bool();
                state.playing = !engine.IsPaused().as_bool() && !state.ended;
                playing = state.playing;
                state.has_video = has_video;
            }
        }
    }

    /// Plays the picture of a video without its sound, from frames read one
    /// by one. Says why when there is no picture to show either.
    unsafe fn show_pictures_only(&self) -> Result<(), &'static str> {
        unsafe {
            let tags = lock(&self.shared).state.tags.clone();
            let mut pictures = match Pictures::open(&self.path) {
                Opened::Ready(pictures) => pictures,
                Opened::NoDecoder(codec) => {
                    let codec = if tags.video_codec.is_empty() {
                        codec
                    } else {
                        tags.video_codec
                    };
                    return Err(if codec.is_empty() {
                        t(CANNOT_PLAY)
                    } else {
                        kept(tf!("Windows has no decoder for {} video.", codec))
                    });
                }
                Opened::Nothing => return Err(t(CANNOT_PLAY)),
            };
            let silent = pictures.sound.take().map(|codec| {
                let codec = if tags.audio_codec.is_empty() {
                    codec
                } else {
                    tags.audio_codec
                };
                if codec.is_empty() {
                    t(NO_SOUND)
                } else {
                    kept(tf!("No sound: Windows has no decoder for {}.", codec))
                }
            });
            let duration = pictures.duration;

            // As with the engine, a video opens a little way in and goes
            // back to the start when it is played.
            let mut poster = true;
            let mut position = 0.;
            let mut playing = false;
            let mut ended = false;
            // The moment playing began, and where in the video that was.
            let mut clock = (Instant::now(), 0.);
            let mut ahead: Option<(f64, Frame)> = None;
            let first = pictures.frame_at((duration / 4.).min(POSTER_AT_MOST));
            {
                let mut shared = lock(&self.shared);
                shared.frame = first;
                shared.state.failed = None;
                shared.state.silent = silent;
                shared.state.waveform_done = true;
            }

            loop {
                let wait = match (&ahead, playing) {
                    (Some((due, _)), true) => {
                        let now = clock.1 + clock.0.elapsed().as_secs_f64();
                        Duration::from_secs_f64((due - now).clamp(0., 0.04))
                    }
                    (None, true) => Duration::ZERO,
                    (_, false) => Duration::from_millis(40),
                };
                let mut wanted_seek = None;
                let mut message = self.inbox.recv_timeout(wait);
                // A drag along the track asks for many places, and only the
                // newest one matters.
                loop {
                    match message {
                        Ok(Message::Play) => {
                            if poster || ended {
                                wanted_seek = Some(0.);
                            }
                            playing = true;
                            clock = (Instant::now(), position);
                        }
                        Ok(Message::Pause) => playing = false,
                        Ok(Message::Seek(seconds)) => wanted_seek = Some(seconds),
                        Ok(Message::Volume(volume)) => {
                            lock(&self.shared).state.volume = volume.clamp(0., 1.);
                        }
                        Ok(Message::Engine(_)) => {}
                        Ok(Message::Close) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
                        Err(RecvTimeoutError::Timeout) => break,
                    }
                    message = self.inbox.try_recv().map_err(|_| RecvTimeoutError::Timeout);
                }

                let mut newest = None;
                if let Some(seconds) = wanted_seek {
                    let seconds = seconds.clamp(0., duration);
                    poster = false;
                    ended = false;
                    ahead = None;
                    newest = pictures.frame_at(seconds);
                    position = seconds;
                    clock = (Instant::now(), seconds);
                }
                if playing {
                    let now = clock.1 + clock.0.elapsed().as_secs_f64();
                    position = now.min(duration);
                    let mut read = 0;
                    loop {
                        if ahead.is_none() {
                            ahead = pictures.next();
                            read += 1;
                        }
                        let Some((due, frame)) = ahead.take() else {
                            playing = false;
                            ended = true;
                            position = duration;
                            break;
                        };
                        if due > now {
                            ahead = Some((due, frame));
                            break;
                        }
                        newest = Some(frame);
                        // A decoder slower than the film: the clock waits
                        // for it, so the list of commands is still heard.
                        if read >= 3 {
                            clock = (Instant::now(), due);
                            position = due;
                            break;
                        }
                    }
                }

                let mut shared = lock(&self.shared);
                if newest.is_some() {
                    shared.frame = newest;
                }
                let state = &mut shared.state;
                state.loaded = true;
                state.has_video = true;
                state.duration = duration;
                state.position = if poster { 0. } else { position };
                state.seeking = false;
                state.ended = ended;
                state.playing = playing;
            }
        }
    }

    /// The slow, optional parts: the cover and the waveform of an audio file.
    /// They get a thread of their own so that play and pause never wait.
    fn start_extras(&self, has_video: bool) {
        if has_video {
            lock(&self.shared).state.waveform_done = true;
            return;
        }
        let path = self.path.clone();
        let shared = self.shared.clone();
        let cancel = self.cancel.clone();
        let with_waveform = self.with_waveform;
        let alive = self.alive.clone();
        std::thread::spawn(move || unsafe {
            let _alive = alive;
            if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
                lock(&shared).state.waveform_done = true;
                return;
            }
            if let Some(cover) = read_cover(&path) {
                lock(&shared).cover = Some(cover);
            }
            if with_waveform && MFStartup(MF_VERSION, MFSTARTUP_FULL).is_ok() {
                let _ = read_waveform(&path, &shared, &cancel);
                let _ = MFShutdown();
            }
            lock(&shared).state.waveform_done = true;
            CoUninitialize();
        });
    }
}

/// Where the engine draws a frame so that its pixels can be read back.
struct Surface {
    bitmap: IWICBitmap,
    width: u32,
    height: u32,
}

impl Surface {
    unsafe fn for_video(engine: &IMFMediaEngine) -> Option<Self> {
        unsafe {
            let (mut native_width, mut native_height) = (0, 0);
            engine
                .GetNativeVideoSize(Some(&mut native_width), Some(&mut native_height))
                .ok()?;
            let (width, height) = fit(native_width, native_height, FRAME_BOX)?;
            let factory: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
            let bitmap = factory
                .CreateBitmap(
                    width,
                    height,
                    &GUID_WICPixelFormat32bppBGRA,
                    WICBitmapCacheOnLoad,
                )
                .ok()?;
            Some(Self {
                bitmap,
                width,
                height,
            })
        }
    }

    unsafe fn grab(&self, engine: &IMFMediaEngine) -> Option<Frame> {
        unsafe {
            let target = RECT {
                left: 0,
                top: 0,
                right: self.width as i32,
                bottom: self.height as i32,
            };
            engine
                .TransferVideoFrame(&self.bitmap, None, &target, None)
                .ok()?;
            let all = WICRect {
                X: 0,
                Y: 0,
                Width: self.width as i32,
                Height: self.height as i32,
            };
            let pixels = self.bitmap.Lock(&all, WICBitmapLockRead.0 as u32).ok()?;
            let stride = pixels.GetStride().ok()? as usize;
            let (mut size, mut data) = (0u32, std::ptr::null_mut());
            pixels.GetDataPointer(&mut size, &mut data).ok()?;
            if data.is_null() {
                return None;
            }
            let source = std::slice::from_raw_parts(data, size as usize);
            let row = self.width as usize * 4;
            let mut bgra = Vec::with_capacity(row * self.height as usize);
            for line in source.chunks(stride).take(self.height as usize) {
                bgra.extend_from_slice(line.get(..row)?);
            }
            // Video has no transparency, and some decoders leave alpha at 0.
            for pixel in bgra.as_chunks_mut::<4>().0 {
                pixel[3] = 255;
            }
            Some(Frame {
                width: self.width,
                height: self.height,
                bgra,
            })
        }
    }
}

/// What a look for the picture of a video found.
enum Opened {
    Ready(Pictures),
    /// There is a picture, and no decoder for it. Its codec by name, or
    /// nothing where the name is not known.
    NoDecoder(String),
    Nothing,
}

/// The picture of a video, read a frame at a time with no sound beside it.
struct Pictures {
    reader: IMFSourceReader,
    width: u32,
    height: u32,
    /// Rows come bottom first where the buffer cannot say so itself.
    upwards: bool,
    /// In seconds.
    duration: f64,
    /// The codec of the sound that is left out, by name where it has one.
    /// `None` for a video that has no sound.
    sound: Option<String>,
}

impl Pictures {
    unsafe fn open(path: &Path) -> Opened {
        unsafe {
            let video = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
            let codec_of = |reader: &IMFSourceReader, stream: u32| {
                let native = reader.GetNativeMediaType(stream, 0).ok()?;
                let subtype = native.GetGUID(&MF_MT_SUBTYPE).ok()?;
                Some((native, crate::details::codec(&format!("{subtype:?}"))))
            };
            let mut attributes = None;
            let reader = MFCreateAttributes(&mut attributes, 1)
                .and_then(|()| attributes.ok_or_else(windows::core::Error::empty))
                .and_then(|attributes| {
                    // Lets the reader turn what a decoder gives into pixels
                    // of the kind and the size asked for.
                    attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
                    MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), &attributes)
                });
            let Ok(reader) = reader else {
                return Opened::Nothing;
            };
            let Some((native, codec)) = codec_of(&reader, video) else {
                return Opened::Nothing;
            };
            let sound = codec_of(&reader, MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32)
                .map(|(_, codec)| codec);
            let selected = reader
                .SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)
                .and_then(|()| reader.SetStreamSelection(video, true));
            if selected.is_err() {
                return Opened::Nothing;
            }

            let size = native.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0);
            let fitted = fit((size >> 32) as u32, size as u32, FRAME_BOX);
            let ask = |size: Option<(u32, u32)>| -> windows::core::Result<()> {
                let wanted = MFCreateMediaType()?;
                wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                wanted.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
                if let Some((width, height)) = size {
                    wanted.SetUINT64(&MF_MT_FRAME_SIZE, ((width as u64) << 32) | height as u64)?;
                }
                reader.SetCurrentMediaType(video, None, &wanted)
            };
            // Scaled down where the reader will do it, and whole where not.
            if fitted.is_none_or(|size| ask(Some(size)).is_err()) && ask(None).is_err() {
                return Opened::NoDecoder(codec);
            }
            let mut pictures = Self {
                reader,
                width: 0,
                height: 0,
                upwards: false,
                duration: 0.,
                sound,
            };
            if !pictures.read_shape() {
                return Opened::NoDecoder(codec);
            }
            let length = pictures
                .reader
                .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
                .map(|length| PropVariantToInt64WithDefault(&length, 0))
                .unwrap_or(0);
            pictures.duration = (length as f64 / 10_000_000.).max(0.);
            Opened::Ready(pictures)
        }
    }

    /// Takes the size of a frame from the reader, which may change it in
    /// the middle of a file.
    unsafe fn read_shape(&mut self) -> bool {
        unsafe {
            let video = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
            let Ok(actual) = self.reader.GetCurrentMediaType(video) else {
                return false;
            };
            let size = actual.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0);
            self.width = (size >> 32) as u32;
            self.height = size as u32;
            self.upwards = actual
                .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                .is_ok_and(|stride| (stride as i32) < 0);
            self.width > 0 && self.height > 0
        }
    }

    /// The next frame and the moment it belongs to, in seconds. `None` at
    /// the end of the video, and where it cannot be read any further.
    unsafe fn next(&mut self) -> Option<(f64, Frame)> {
        unsafe {
            let video = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
            // A read may come back with news and no frame.
            for _ in 0..8 {
                let (mut flags, mut time, mut sample) = (0u32, 0i64, None);
                self.reader
                    .ReadSample(
                        video,
                        0,
                        None,
                        Some(&mut flags),
                        Some(&mut time),
                        Some(&mut sample),
                    )
                    .ok()?;
                if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0
                    && !self.read_shape()
                {
                    return None;
                }
                if let Some(sample) = sample {
                    let buffer = sample.ConvertToContiguousBuffer().ok()?;
                    return Some((time as f64 / 10_000_000., self.copy(&buffer)?));
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    return None;
                }
            }
            None
        }
    }

    /// The frame on show at `seconds`. A reader lands on the key frame
    /// before the place asked for, so the frames up to it are read past.
    unsafe fn frame_at(&mut self, seconds: f64) -> Option<Frame> {
        unsafe {
            let position = PROPVARIANT::from((seconds * 10_000_000.) as i64);
            self.reader
                .SetCurrentPosition(&GUID::zeroed(), &position)
                .ok()?;
            let mut found = None;
            for _ in 0..SEEK_READS_AT_MOST {
                let Some((time, frame)) = self.next() else {
                    break;
                };
                found = Some(frame);
                if time + 0.02 >= seconds {
                    break;
                }
            }
            found
        }
    }

    unsafe fn copy(&self, buffer: &IMFMediaBuffer) -> Option<Frame> {
        unsafe {
            let row = self.width as usize * 4;
            let rows = self.height as usize;
            let mut bgra = Vec::with_capacity(row * rows);
            if let Ok(flat) = buffer.cast::<IMF2DBuffer>() {
                // The top row and the way to the next one, which is
                // backwards in a picture kept bottom row first.
                let (mut top, mut pitch) = (std::ptr::null_mut::<u8>(), 0i32);
                flat.Lock2D(&mut top, &mut pitch).ok()?;
                if !top.is_null() && pitch.unsigned_abs() as usize >= row {
                    for line in 0..rows as isize {
                        let start = top.offset(line * pitch as isize);
                        bgra.extend_from_slice(std::slice::from_raw_parts(start, row));
                    }
                }
                let _ = flat.Unlock2D();
            } else {
                let (mut data, mut size) = (std::ptr::null_mut(), 0u32);
                buffer.Lock(&mut data, None, Some(&mut size)).ok()?;
                let bytes = std::slice::from_raw_parts(data, size as usize);
                if bytes.len() >= row * rows {
                    let lines = bytes.chunks_exact(row).take(rows);
                    if self.upwards {
                        lines.rev().for_each(|line| bgra.extend_from_slice(line));
                    } else {
                        lines.for_each(|line| bgra.extend_from_slice(line));
                    }
                }
                let _ = buffer.Unlock();
            }
            if bgra.len() != row * rows {
                return None;
            }
            for pixel in bgra.as_chunks_mut::<4>().0 {
                pixel[3] = 255;
            }
            Some(Frame {
                width: self.width,
                height: self.height,
                bgra,
            })
        }
    }
}

/// A sentence with the name of a codec in it, kept for as long as Estiba
/// runs. There are only so many codecs, so only so many sentences.
fn kept(sentence: String) -> &'static str {
    static KEPT: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    let mut kept = KEPT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(known) = kept.iter().find(|known| **known == sentence) {
        return *known;
    }
    let sentence: &'static str = sentence.leak();
    kept.push(sentence);
    sentence
}

/// The largest size with the same shape that fits in `inside`, never larger
/// than the original and with even sides, which is what decoders expect.
fn fit(width: u32, height: u32, inside: (u32, u32)) -> Option<(u32, u32)> {
    if width == 0 || height == 0 {
        return None;
    }
    let scale = (inside.0 as f64 / width as f64)
        .min(inside.1 as f64 / height as f64)
        .min(1.);
    let side = |length: u32| (((length as f64 * scale) as u32) & !1).max(2);
    Some((side(width), side(height)))
}

const fn key(fmtid: u128, pid: u32) -> PROPERTYKEY {
    PROPERTYKEY {
        fmtid: GUID::from_u128(fmtid),
        pid,
    }
}

const MUSIC: u128 = 0x56a3372e_ce9c_11d2_9f0e_006097c686f6;
const AUDIO: u128 = 0x64440490_4c8b_11d1_8b70_080036b11a03;
const VIDEO: u128 = 0x64440491_4c8b_11d1_8b70_080036b11a03;
const PKEY_TITLE: PROPERTYKEY = key(0xf29f85e0_4ff9_1068_ab91_08002b27b3d9, 2);
const PKEY_ARTIST: PROPERTYKEY = key(MUSIC, 2);
const PKEY_ALBUM: PROPERTYKEY = key(MUSIC, 4);
const PKEY_YEAR: PROPERTYKEY = key(MUSIC, 5);
const PKEY_GENRE: PROPERTYKEY = key(MUSIC, 11);
const PKEY_AUDIO_FORMAT: PROPERTYKEY = key(AUDIO, 2);
const PKEY_AUDIO_BIT_RATE: PROPERTYKEY = key(AUDIO, 4);
const PKEY_SAMPLE_RATE: PROPERTYKEY = key(AUDIO, 5);
const PKEY_CHANNELS: PROPERTYKEY = key(AUDIO, 7);
const PKEY_FRAME_WIDTH: PROPERTYKEY = key(VIDEO, 3);
const PKEY_FRAME_HEIGHT: PROPERTYKEY = key(VIDEO, 4);
const PKEY_FRAME_RATE: PROPERTYKEY = key(VIDEO, 6);
const PKEY_VIDEO_BIT_RATE: PROPERTYKEY = key(VIDEO, 8);
const PKEY_VIDEO_COMPRESSION: PROPERTYKEY = key(VIDEO, 10);

/// What the file says about itself, as Explorer's Details tab reads it.
fn read_tags(path: &Path) -> Tags {
    unsafe {
        let Ok(store) = SHGetPropertyStoreFromParsingName::<_, _, IPropertyStore>(
            &HSTRING::from(path.as_os_str()),
            None,
            GPS_DEFAULT,
        ) else {
            return Tags::default();
        };
        let text = |key: &PROPERTYKEY| -> String {
            let Ok(value) = store.GetValue(key) else {
                return String::new();
            };
            let Ok(words) = PropVariantToStringAlloc(&value) else {
                return String::new();
            };
            let text = words.to_string().unwrap_or_default();
            CoTaskMemFree(Some(words.0 as *const _));
            text.trim().to_string()
        };
        let number = |key: &PROPERTYKEY| -> u32 {
            store
                .GetValue(key)
                .map(|value| PropVariantToUInt32WithDefault(&value, 0))
                .unwrap_or(0)
        };
        let (width, height) = (number(&PKEY_FRAME_WIDTH), number(&PKEY_FRAME_HEIGHT));
        Tags {
            title: text(&PKEY_TITLE),
            artist: text(&PKEY_ARTIST),
            album: text(&PKEY_ALBUM),
            year: number(&PKEY_YEAR),
            genre: text(&PKEY_GENRE),
            bit_rate: number(&PKEY_AUDIO_BIT_RATE) + number(&PKEY_VIDEO_BIT_RATE),
            sample_rate: number(&PKEY_SAMPLE_RATE),
            channels: number(&PKEY_CHANNELS),
            frame_size: (width > 0 && height > 0).then_some((width, height)),
            frame_rate: number(&PKEY_FRAME_RATE) as f32 / 1000.,
            video_codec: crate::details::codec(&text(&PKEY_VIDEO_COMPRESSION)),
            audio_codec: crate::details::codec(&text(&PKEY_AUDIO_FORMAT)),
        }
    }
}

/// The picture stored in the file, if it has one. A file without one gives
/// nothing, not the icon of its type.
fn read_cover(path: &Path) -> Option<Frame> {
    unsafe {
        let item: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None).ok()?;
        let bitmap = item
            .GetImage(
                SIZE {
                    cx: COVER_SIDE,
                    cy: COVER_SIDE,
                },
                SIIGBF_THUMBNAILONLY,
            )
            .ok()?;
        let screen = GetDC(None);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                ..Default::default()
            },
            ..Default::default()
        };
        // The first call only fills in the size.
        let mut frame = None;
        if GetDIBits(screen, bitmap, 0, 0, None, &mut info, DIB_RGB_COLORS) != 0 {
            let width = info.bmiHeader.biWidth.unsigned_abs();
            let height = info.bmiHeader.biHeight.unsigned_abs();
            info.bmiHeader.biHeight = -(height as i32);
            info.bmiHeader.biBitCount = 32;
            info.bmiHeader.biCompression = BI_RGB.0;
            let mut bgra = vec![0u8; width as usize * height as usize * 4];
            let rows = GetDIBits(
                screen,
                bitmap,
                0,
                height,
                Some(bgra.as_mut_ptr().cast()),
                &mut info,
                DIB_RGB_COLORS,
            );
            if rows as u32 == height && width > 0 {
                for pixel in bgra.as_chunks_mut::<4>().0 {
                    pixel[3] = 255;
                }
                frame = Some(Frame {
                    width,
                    height,
                    bgra,
                });
            }
        }
        ReleaseDC(None, screen);
        let _ = DeleteObject(bitmap.into());
        frame
    }
}

/// Decodes the audio and keeps the loudest sample of each slice of time.
/// Peaks are published as they are found, so the drawing grows from the left.
unsafe fn read_waveform(
    path: &Path,
    shared: &Mutex<Shared>,
    cancel: &AtomicBool,
) -> windows::core::Result<()> {
    unsafe {
        let reader: IMFSourceReader =
            MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None)?;
        let audio = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(audio, true)?;
        let wanted = MFCreateMediaType()?;
        wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        wanted.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        reader.SetCurrentMediaType(audio, None, &wanted)?;
        let actual = reader.GetCurrentMediaType(audio)?;
        if actual.GetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE)? != 16 {
            return Err(windows::core::Error::empty());
        }
        let channels = actual.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?.max(1) as usize;
        let rate = actual.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?.max(1) as f64;
        let length = reader
            .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)?;
        // In units of 100 nanoseconds, like every time below.
        let length = PropVariantToInt64WithDefault(&length, 0);
        if length <= 0 {
            return Err(windows::core::Error::empty());
        }
        let slice = (length as f64 / WAVEFORM_PEAKS as f64).max(1.);
        let whole = length as f64 / 10_000_000. <= DECODE_WHOLE_UP_TO;

        let mut peaks = vec![0f32; WAVEFORM_PEAKS];
        let mut published = 0;
        let mut jump = 0;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            if !whole {
                // A long file is sampled: one short read at the start of each
                // slice instead of hours of decoding.
                if jump == WAVEFORM_PEAKS {
                    break;
                }
                let position = PROPVARIANT::from((jump as f64 * slice) as i64);
                reader.SetCurrentPosition(&GUID::zeroed(), &position)?;
            }
            let (mut flags, mut time, mut sample) = (0u32, 0i64, None);
            reader.ReadSample(
                audio,
                0,
                None,
                Some(&mut flags),
                Some(&mut time),
                Some(&mut sample),
            )?;
            let ended = flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0;
            // A decoder hands over as much sound as it likes at once, so
            // each frame finds its own slice from where the buffer starts.
            let mut place = if whole {
                time as f64 / slice
            } else {
                jump as f64
            };
            let per_frame = if whole {
                10_000_000. / rate / slice
            } else {
                0.
            };
            if let Some(sample) = sample {
                let buffer = sample.ConvertToContiguousBuffer()?;
                let (mut data, mut size) = (std::ptr::null_mut(), 0u32);
                buffer.Lock(&mut data, None, Some(&mut size))?;
                let bytes = std::slice::from_raw_parts(data, size as usize);
                // One channel in every frame, and one frame in four, is
                // plenty to find how loud a slice gets.
                for frame in bytes.chunks_exact(2 * channels).step_by(4) {
                    let value = i16::from_le_bytes([frame[0], frame[1]]);
                    let slot = (place as usize).min(WAVEFORM_PEAKS - 1);
                    peaks[slot] = peaks[slot].max(value.unsigned_abs() as f32 / 32768.);
                    place += per_frame * 4.;
                }
                buffer.Unlock()?;
            }
            jump += 1;
            let filled = if ended || (!whole && jump == WAVEFORM_PEAKS) {
                WAVEFORM_PEAKS
            } else {
                (place as usize).min(WAVEFORM_PEAKS - 1)
            };
            if filled >= published + 12 || filled == WAVEFORM_PEAKS {
                published = filled;
                let mut shared = lock(shared);
                shared.state.waveform = Arc::new(peaks.clone());
                shared.state.waveform_filled = filled;
            }
            if ended {
                break;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_keep_their_shape_and_never_grow() {
        assert_eq!(fit(1920, 1080, (1280, 720)), Some((1280, 720)));
        assert_eq!(fit(3840, 1600, (1280, 720)), Some((1280, 532)));
        assert_eq!(fit(1080, 1920, (1280, 720)), Some((404, 720)));
        assert_eq!(fit(640, 360, (1280, 720)), Some((640, 360)));
        assert_eq!(fit(641, 361, (1280, 720)), Some((640, 360)));
        assert_eq!(fit(0, 360, (1280, 720)), None);
    }

    #[test]
    fn a_sentence_is_kept_once() {
        let first = kept("Windows has no decoder for Tide video.".to_string());
        let second = kept("Windows has no decoder for Tide video.".to_string());
        assert!(std::ptr::eq(first, second));
        assert_eq!(first, "Windows has no decoder for Tide video.");
    }

    #[test]
    fn a_state_settles_when_nothing_can_change() {
        let mut state = State::default();
        assert!(state.busy());
        state.loaded = true;
        state.waveform_done = true;
        assert!(!state.busy());
        state.playing = true;
        assert!(state.busy());
        state.failed = Some(t(CANNOT_PLAY));
        assert!(!state.busy());
    }
}
