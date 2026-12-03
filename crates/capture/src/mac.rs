//! [`MacCapture`]: capture through ScreenCaptureKit, a single stream for the screen, the Mac audio
//! (all system audio except Greffier's own) and the default microphone (macOS 15 and later).
//! Samples arrive on a serial dispatch queue; the writer and the mixer live behind a Mutex that
//! only this queue touches during the recording.
//!
//! The screen recorded is the active one, the screen with the focus (see [`crate::following`]): the
//! stream starts on it (the main screen if it cannot be told), and a watcher thread reads it and
//! the connected screens at [`FOCUS_POLL`] to feed a [`Follower`]; on its decisions, the stream's
//! filter changes to another screen, live, without stopping the stream (the audio keeps flowing).
//! The active screen comes from the frontmost app (NSWorkspace), macOS's list of windows on screen
//! (CoreGraphics: front to back, with their owner, layer and frame) and, when that app has no
//! window in front, the pointer; none of them needs a permission (the window list's titles would, but they
//! are not read). The frame size is fixed for the whole recording ([`frame_size`]: the largest
//! screen's at the start); ScreenCaptureKit scales every screen to fit in it, with black bars,
//! aspect ratio kept. Without the screen (audio only), the stream is on the main screen, as its
//! filter needs one, and follows nothing.
//!
//! When the stream's screen is unplugged, ScreenCaptureKit stops the whole stream (no capture
//! source) before the watcher sees the screen go. The delegate wakes the watcher at once, which
//! opens a new stream, with the same configuration, output and queue, on the active screen or else
//! the main one ([`Follower::fallback`]), for up to [`RESTART_TIMEOUT`]. The writer
//! stays: it repeats the last frame across the gap and the mixer places the new stream's audio by
//! its timestamps (the same host clock), so the file goes on, in sync, after a short silence. Any
//! other stop of the stream (permission revoked…) ends the recording, as before.
//!
//! Greffier's own windows are left out of the recording (its preview of the recording, above all):
//! every filter the stream gets, at its start, on a switch to another screen and on a restart,
//! excludes Greffier's application, as the Mac audio already leaves out Greffier's sound. The
//! recording page's preview reads the latest frame the stream delivered ([`Capture::preview`]):
//! the capture queue only keeps a reference to it; the app thread scales it down to RGBA, a few
//! times a second, while the page shows ([`crate::preview`]).
//!
//! Permissions: the screen and the Mac audio depend on the same macOS permission ("Screen & System
//! Audio Recording"); the microphone on its own. They can only be granted to an installed, signed
//! `Greffier.app` (`cargo xtask install-app`), not through `cargo run` (the terminal asks for them
//! then).

use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
use objc2_core_audio_types::{AudioBufferList, kAudioFormatFlagIsFloat, kAudioFormatFlagIsNonInterleaved, kAudioFormatLinearPCM};
use objc2_app_kit::NSWorkspace;
use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFRetained, CFRunLoop, CFString, CFType, CGPoint, CGRect};
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayBounds, CGDisplayPixelsHigh, CGDisplayPixelsWide, CGError, CGEvent, CGGetActiveDisplayList, CGGetDisplaysWithPoint, CGMainDisplayID, CGPreflightScreenCaptureAccess,
    CGRectMakeWithDictionaryRepresentation, CGRequestScreenCaptureAccess, CGWindowListCopyWindowInfo, CGWindowListOption, kCGDisplayStreamYCbCrMatrix_ITU_R_709_2, kCGNullWindowID, kCGWindowAlpha,
    kCGWindowBounds, kCGWindowLayer, kCGWindowOwnerPID,
};
use objc2_core_media::{CMAudioFormatDescriptionGetStreamBasicDescription, CMBlockBuffer, CMSampleBuffer, CMTime};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeight, CVPixelBufferGetHeightOfPlane, CVPixelBufferGetPixelFormatType, CVPixelBufferGetPlaneCount,
    CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, kCVReturnSuccess,
};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCRunningApplication, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamDelegate, SCStreamErrorCode, SCStreamErrorDomain, SCStreamOutput, SCStreamOutputType,
};

use greffier_core::adapters::{Permission, Permissions, Capture, CaptureRequest, PermissionState, CaptureState, Levels, PreviewFrame, PREVIEW_BOUNDS};

use crate::writer::{Writer, FRAMES_PER_SECOND};
use crate::mixing::{self, Mixer, Source, SAMPLE_RATE};
use crate::following::{self, Follower, Observation, Rect, Window};
use crate::preview::{self, Nv12};

/// Maximum frame size: 1080p (spec #1).
pub const MAX_WIDTH: usize = 1920;
pub const MAX_HEIGHT: usize = 1080;

/// The frame size: the screen's size in pixels, scaled down to fit in [`MAX_WIDTH`] ×
/// [`MAX_HEIGHT`] keeping its aspect ratio, with even dimensions.
pub fn image_size(width: usize, height: usize) -> (usize, usize) {
    let timescale = (MAX_WIDTH as f64 / width as f64).min(MAX_HEIGHT as f64 / height as f64).min(1.0);
    let (l, h) = ((width as f64 * timescale).round() as usize, (height as f64 * timescale).round() as usize);
    (l.min(MAX_WIDTH) & !1, h.min(MAX_HEIGHT) & !1)
}

/// The frame size of a recording, fixed for its whole length: the [`image_size`] of the largest
/// screen connected at the start (by frame area; the main screen on a tie). The screens are given
/// in pixels as CoreGraphics counts them, the main one apart. Every other screen the recording
/// follows is fitted in it, with black bars.
pub fn frame_size(main: (usize, usize), others: &[(usize, usize)]) -> (usize, usize) {
    let mut largest = image_size(main.0, main.1);
    for &(width, height) in others {
        let size = image_size(width, height);
        if size.0 * size.1 > largest.0 * largest.1 {
            largest = size;
        }
    }
    largest
}

/// What the capture queue shares with the app thread.
struct Shared {
    state: Mutex<State>,
    /// Seconds written (f64 as bits), levels (f32 as bits).
    duration: AtomicU64,
    micro: AtomicU32,
    mac_audio: AtomicU32,
    screen: bool,
    /// At least one audio source.
    audio: bool,
    stopped: AtomicBool,
    /// The stream stopped on its own: the error is in `State::error`.
    broken: AtomicBool,
    /// ScreenCaptureKit stopped the stream because its screen is gone: the watcher restarts it on
    /// another one.
    source_lost: AtomicBool,
    /// The app thread asked the watcher to stop.
    quit: AtomicBool,
    /// Wakes the watcher up at once, without waiting for its next poll (stop, screen lost).
    wake: mpsc::Sender<()>,
    /// The latest frame, for the preview. Its own lock, held only to swap or copy a reference:
    /// the capture queue never waits for the app thread (it skips a frame if the lock is taken).
    latest: Mutex<Latest>,
}

/// The latest frame the stream delivered, and its number since the start.
#[derive(Default)]
struct Latest {
    frame: Option<Frame>,
    sequence: u64,
}

/// A frame shared with the app thread, which only reads it.
#[derive(Clone)]
struct Frame(CFRetained<CVPixelBuffer>);
// SAFETY: a CVPixelBuffer is reference-counted thread-safely, and both threads only read its
// pixels (each under its own read-only lock of the base address).
unsafe impl Send for Frame {}

struct State {
    writer: Option<Writer>,
    mixer: Mixer,
    /// The stream's last error (unexpected stop).
    error: Option<String>,
}

impl Shared {
    fn receive(&self, buffer: &CMSampleBuffer, kind: SCStreamOutputType) {
        if self.stopped.load(Ordering::Relaxed) {
            return;
        }
        unsafe {
            if !buffer.is_valid() || !buffer.data_is_ready() {
                return;
            }
        }
        let t = unsafe { buffer.presentation_time_stamp() };
        let Ok(mut state) = self.state.lock() else { return };
        let state = &mut *state;
        let Some(writer) = state.writer.as_mut() else { return };
        if kind == SCStreamOutputType::Screen {
            if !self.screen {
                return;
            }
            // "Idle" frames (the screen hasn't changed) have no pixels.
            if let Some(image) = unsafe { buffer.image_buffer() } {
                writer.image(&image, t);
                // The newest frame is also the writer's (pending or last): keeping it holds no
                // extra buffer from ScreenCaptureKit's pool.
                if let Ok(mut latest) = self.latest.try_lock() {
                    latest.frame = Some(Frame(image));
                    latest.sequence += 1;
                }
            }
            // With no audio source, the audio tracks are silence, at the pace of the frames.
            if !self.audio {
                let origin = writer.origin(t);
                let end = unsafe { t.subtract(origin).seconds() } * f64::from(SAMPLE_RATE);
                if let Some(block) = state.mixer.silence_until(end.max(0.0) as u64) {
                    writer.audio(&block);
                }
            }
        } else {
            let source = if kind == SCStreamOutputType::Microphone { Source::Micro } else { Source::MacAudio };
            let Some(frames) = pcm_stereo_48k(buffer) else { return };
            let level = mixing::level(&frames);
            let gauge = if source == Source::Micro { &self.micro } else { &self.mac_audio };
            // Rise immediately, fall gently.
            let before = f32::from_bits(gauge.load(Ordering::Relaxed));
            gauge.store(level.max(before * 0.8).to_bits(), Ordering::Relaxed);
            let origin = writer.origin(t);
            let start = unsafe { t.subtract(origin).seconds() } * f64::from(SAMPLE_RATE);
            state.mixer.push(source, start.round() as i64, &frames);
            while let Some(block) = state.mixer.pull() {
                writer.audio(&block);
            }
        }
        self.duration.store(writer.duration().to_bits(), Ordering::Relaxed);
        // The file can no longer be written: stop now, so the user knows during the meeting
        // instead of at the end.
        if let Some(f) = writer.failure()
            && !self.broken.load(Ordering::Relaxed)
        {
            state.error = Some(format!("le fichier ne peut plus être écrit ({f})"));
            self.broken.store(true, Ordering::Relaxed);
        }
    }
}

/// The samples of an audio buffer, as interleaved stereo at 48 kHz.
fn pcm_stereo_48k(buffer: &CMSampleBuffer) -> Option<Vec<f32>> {
    unsafe {
        let format = buffer.format_description()?;
        let asbd = CMAudioFormatDescriptionGetStreamBasicDescription(&format).as_ref()?;
        if asbd.mFormatID != kAudioFormatLinearPCM {
            return None;
        }
        let is_float = asbd.mFormatFlags & kAudioFormatFlagIsFloat != 0;
        let non_interleaved = asbd.mFormatFlags & kAudioFormatFlagIsNonInterleaved != 0;
        let channels = asbd.mChannelsPerFrame.max(1) as usize;
        let bits = asbd.mBitsPerChannel;
        if !(is_float && bits == 32 || !is_float && bits == 16) {
            return None;
        }
        let mut size = 0usize;
        buffer.audio_buffer_list_with_retained_block_buffer(&mut size, ptr::null_mut(), 0, None, None, 0, ptr::null_mut());
        if size == 0 {
            return None;
        }
        // A variable-length, aligned AudioBufferList.
        let mut storage = vec![0u64; size.div_ceil(8)];
        let list = storage.as_mut_ptr() as *mut AudioBufferList;
        let mut block: *mut CMBlockBuffer = ptr::null_mut();
        // kCMSampleBufferFlag_AudioBufferList_Assure16ByteAlignment
        let s = buffer.audio_buffer_list_with_retained_block_buffer(ptr::null_mut(), list, size, None, None, 1, &mut block);
        if s != 0 || block.is_null() {
            return None;
        }
        let _guard = CFRetained::from_raw(NonNull::new_unchecked(block));
        let n = (*list).mNumberBuffers as usize;
        let buffers = std::slice::from_raw_parts((*list).mBuffers.as_ptr(), n);
        let read = |b: &objc2_core_audio_types::AudioBuffer| -> Vec<f32> {
            if b.mData.is_null() {
                return Vec::new();
            }
            if is_float {
                std::slice::from_raw_parts(b.mData as *const f32, b.mDataByteSize as usize / 4).to_vec()
            } else {
                std::slice::from_raw_parts(b.mData as *const i16, b.mDataByteSize as usize / 2).iter().map(|x| f32::from(*x) / 32768.0).collect()
            }
        };
        let interleaved: Vec<f32>;
        let channels_read;
        if non_interleaved && n > 1 {
            let planes: Vec<Vec<f32>> = buffers.iter().map(read).collect();
            let frames = planes.iter().map(Vec::len).min().unwrap_or(0);
            channels_read = planes.len();
            interleaved = (0..frames).flat_map(|i| planes.iter().map(move |p| p[i])).collect();
        } else {
            interleaved = buffers.first().map(read).unwrap_or_default();
            channels_read = if non_interleaved { 1 } else { channels };
        }
        Some(mixing::to_stereo_48k(&interleaved, channels_read, asbd.mSampleRate))
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; the class doesn't override dealloc.
    #[unsafe(super(NSObject))]
    #[name = "GreffierCaptureOutput"]
    #[ivars = Arc<Shared>]
    struct Output;

    unsafe impl NSObjectProtocol for Output {}

    unsafe impl SCStreamOutput for Output {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn received(&self, _stream: &SCStream, buffer: &CMSampleBuffer, kind: SCStreamOutputType) {
            self.ivars().receive(buffer, kind);
        }
    }

    unsafe impl SCStreamDelegate for Output {
        #[unsafe(method(stream:didStopWithError:))]
        fn stopped(&self, _stream: &SCStream, error: &NSError) {
            // SAFETY: an immutable string constant.
            let domain = unsafe { SCStreamErrorDomain };
            if error.code() == SCStreamErrorCode::NoCaptureSource.0 && error.domain().isEqualToString(domain) {
                self.ivars().source_lost.store(true, Ordering::Relaxed);
                // The restart begins now, not at the next poll.
                let _ = self.ivars().wake.send(());
                return;
            }
            eprintln!("greffier-capture: the stream stopped: {}", crate::writer::error(error));
            if let Ok(mut e) = self.ivars().state.lock() {
                e.error = Some(error.localizedDescription().to_string());
            }
            self.ivars().broken.store(true, Ordering::Relaxed);
        }
    }
);

impl Output {
    fn new(shared: Arc<Shared>) -> Retained<Output> {
        let this = Output::alloc().set_ivars(shared);
        unsafe { msg_send![super(this), init] }
    }
}

/// A recording in progress, as the app thread sees it.
struct Running {
    shared: Arc<Shared>,
    queue: DispatchRetained<DispatchQueue>,
    _output: Retained<Output>,
    watcher: Watcher,
}

/// How often the active screen and the connected screens are read: 5 times per second. It adds at
/// most a fifth of a second to [`following::FOCUS_DEBOUNCE`]; a reading costs about 1.5 ms, mostly
/// macOS's window list.
pub const FOCUS_POLL: Duration = Duration::from_millis(200);

/// How long the watcher tries to restart the stream on another screen after losing its own,
/// before the recording stops.
pub const RESTART_TIMEOUT: Duration = Duration::from_secs(5);

/// The pause between two attempts to restart the stream.
const RESTART_INTERVAL: Duration = Duration::from_millis(250);

/// What every stream of a recording is made of (a new one replaces it if its screen is lost).
struct StreamParts {
    config: Retained<SCStreamConfiguration>,
    output: Retained<Output>,
    queue: DispatchRetained<DispatchQueue>,
    kinds: Vec<SCStreamOutputType>,
    /// Greffier, as ScreenCaptureKit knows it: left out of every filter.
    greffier: Option<Retained<SCRunningApplication>>,
}

impl StreamParts {
    /// Takes Greffier from freshly fetched shareable content; keeps the one known if it is not
    /// there (the process has not changed).
    fn find_greffier(&mut self, content: &SCShareableContent) {
        if let Some(app) = greffier_in(content) {
            self.greffier = Some(app);
        } else if self.greffier.is_none() {
            eprintln!("greffier-capture: Greffier is not among the shareable applications, its windows may show in the recording");
        }
    }

    /// The whole of `screen`, Greffier's windows left out.
    fn filter(&self, screen: &SCDisplay) -> Retained<SCContentFilter> {
        let excluded: Retained<NSArray<SCRunningApplication>> = match &self.greffier {
            Some(app) => NSArray::from_retained_slice(std::slice::from_ref(app)),
            None => NSArray::new(),
        };
        unsafe { SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(SCContentFilter::alloc(), screen, &excluded, &NSArray::new()) }
    }

    /// A started stream on `screen`; the wait for ScreenCaptureKit gives up when `stop` says so.
    fn open(&self, screen: &SCDisplay, stop: Option<&dyn Fn() -> bool>) -> Result<Retained<SCStream>, String> {
        unsafe {
            let filter = self.filter(screen);
            let delegate = ProtocolObject::from_ref(&*self.output);
            let stream = SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), &filter, &self.config, Some(delegate));
            let output: &ProtocolObject<dyn SCStreamOutput> = ProtocolObject::from_ref(&*self.output);
            for kind in &self.kinds {
                stream.addStreamOutput_type_sampleHandlerQueue_error(output, *kind, Some(&self.queue)).map_err(|e| format!("sortie de capture : {}", e.localizedDescription()))?;
            }
            if let Err(e) = completion(|b| stream.startCaptureWithCompletionHandler(Some(b)), "démarrage", stop) {
                // In case it starts after all, once nobody waits for it.
                stream.stopCaptureWithCompletionHandler(None);
                return Err(e);
            }
            Ok(stream)
        }
    }
}

/// The watcher thread: it gives the stream back when it stops.
struct Watcher {
    thread: JoinHandle<Option<SendRetained<SCStream>>>,
}

/// Moves the watcher's state to its thread.
struct SendWatch(Watch);
// SAFETY: the Objective-C objects inside are only used by the watcher thread once handed over.
unsafe impl Send for SendWatch {}

impl Watcher {
    /// Starts the thread, before the stream (if it cannot start, nothing is captured yet); it
    /// waits for its state on the returned sender.
    fn spawn(wake: mpsc::Receiver<()>) -> Result<(Watcher, mpsc::Sender<SendWatch>), String> {
        let (hand_over, handed) = mpsc::channel::<SendWatch>();
        let thread = std::thread::Builder::new()
            .name("greffier-screens".into())
            .spawn(move || {
                let SendWatch(mut watch) = handed.recv().ok()?;
                watch.run(&wake);
                Some(SendRetained(watch.stream))
            })
            .map_err(|e| format!("fil de surveillance des écrans : {e}"))?;
        Ok((Watcher { thread }, hand_over))
    }

    /// Stops the thread (at most one wait slice if it is waiting for ScreenCaptureKit) and returns
    /// the stream.
    fn stop(self, shared: &Shared) -> Option<Retained<SCStream>> {
        shared.quit.store(true, Ordering::Relaxed);
        let _ = shared.wake.send(());
        self.thread.join().ok().flatten().map(|s| s.0)
    }
}

/// The watcher's state, on its thread.
struct Watch {
    parts: StreamParts,
    stream: Retained<SCStream>,
    shared: Arc<Shared>,
    /// Follow the active screen (the screen is recorded).
    follow: bool,
    follower: Follower,
    start: Instant,
    screens: Vec<CGDirectDisplayID>,
    /// The shareable screens as last fetched (at the start, on each switch).
    shareable: Vec<Retained<SCDisplay>>,
    /// Since when the recorded screen is lost, and the last attempt to restart elsewhere.
    lost: Option<(Instant, Instant)>,
    /// The screens tried in vain since then.
    tried: Vec<CGDirectDisplayID>,
}

impl Watch {
    /// Polls every [`FOCUS_POLL`] (every [`RESTART_INTERVAL`] while the stream is being
    /// restarted), or at once when woken up, until asked to stop or the stream breaks.
    fn run(&mut self, wake: &mpsc::Receiver<()>) {
        loop {
            let wait = if self.lost.is_some() { RESTART_INTERVAL } else { FOCUS_POLL };
            if let Err(mpsc::RecvTimeoutError::Disconnected) = wake.recv_timeout(wait) {
                return;
            }
            if self.shared.quit.load(Ordering::Relaxed) || self.shared.broken.load(Ordering::Relaxed) {
                return;
            }
            autoreleasepool(|_| {
                if self.shared.source_lost.load(Ordering::Relaxed) {
                    self.restart();
                } else if self.follow {
                    self.follow_focus();
                }
            });
        }
    }

    /// Feeds the follower and applies its decision. A decision that cannot be applied leaves the
    /// stream on its screen.
    fn follow_focus(&mut self) {
        let at = self.start.elapsed();
        let now = connected_screens();
        let mut decision = None;
        if now != self.screens {
            decision = self.follower.displays_changed(&now);
            self.screens = now;
        }
        if decision.is_none() {
            decision = self.follower.observe(Observation { at, display: active_screen(&self.screens) });
        }
        if let Some(target) = decision
            && let Err(e) = self.show_screen(target)
        {
            // The stream was lost meanwhile (the screen it showed is gone): the restart decides,
            // and the screen this switch aimed at is not to be held against it.
            if self.shared.source_lost.load(Ordering::Relaxed) {
                return;
            }
            self.follower.failed();
            if !self.shared.quit.load(Ordering::Relaxed) {
                eprintln!("greffier-capture: the recording stays on screen {}, switching to screen {target} failed: {e}", self.follower.current());
            }
        }
    }

    /// The recorded screen is gone and the stream with it: a new stream on another screen, every
    /// [`RESTART_INTERVAL`] until it works or [`RESTART_TIMEOUT`] has passed.
    fn restart(&mut self) {
        let now = Instant::now();
        let (since, last_try) = self.lost.get_or_insert((now, now - RESTART_INTERVAL));
        if now.duration_since(*last_try) < RESTART_INTERVAL {
            return;
        }
        *last_try = now;
        let since = *since;
        match self.reopen() {
            Ok(target) => {
                eprintln!("greffier-capture: the stream lost its screen, the recording goes on on screen {target} ({:.0} ms later)", since.elapsed().as_secs_f64() * 1000.0);
                self.follower.restarted(target);
                self.lost = None;
                self.tried.clear();
            }
            Err(e) if now.duration_since(since) >= RESTART_TIMEOUT && !self.shared.quit.load(Ordering::Relaxed) => {
                if let Ok(mut state) = self.shared.state.lock() {
                    state.error = Some(format!("l'écran enregistré a disparu et aucun autre ne peut être enregistré ({e})"));
                }
                self.shared.broken.store(true, Ordering::Relaxed);
            }
            Err(_) => {}
        }
    }

    fn reopen(&mut self) -> Result<CGDirectDisplayID, String> {
        let shared = self.shared.clone();
        let quit = || shared.quit.load(Ordering::Relaxed);
        let target = self.follower.fallback(&connected_screens(), &self.tried).ok_or("aucun écran")?;
        self.tried.push(target);
        // The screens as last fetched, without waiting for ScreenCaptureKit: the fallback was there
        // before. Fetched only if it is not among them.
        let known = self.shareable.iter().find(|d| unsafe { d.displayID() } == target).cloned();
        let screen = match known {
            Some(screen) => screen,
            None => {
                let content = shareable_content(Some(&quit))?;
                self.parts.find_greffier(&content);
                self.shareable = unsafe { content.displays() }.iter().collect();
                self.shareable.iter().find(|d| unsafe { d.displayID() } == target).cloned().ok_or("écran introuvable")?
            }
        };
        // Cleared before the new stream starts, so that losing it in turn is not missed.
        self.shared.source_lost.store(false, Ordering::Relaxed);
        match self.parts.open(&screen, Some(&quit)) {
            Ok(stream) => {
                self.stream = stream;
                Ok(target)
            }
            Err(e) => {
                self.shared.source_lost.store(true, Ordering::Relaxed);
                // Maybe a stale screen: fetch them again next time.
                self.shareable.clear();
                Err(e)
            }
        }
    }

    /// Points the stream at another screen, without stopping it. Gives up as soon as the stream
    /// is lost: it no longer has a screen to change.
    fn show_screen(&mut self, id: CGDirectDisplayID) -> Result<(), String> {
        let shared = self.shared.clone();
        let interrupted = || shared.quit.load(Ordering::Relaxed) || shared.source_lost.load(Ordering::Relaxed);
        // Fetched again on each switch: a screen plugged in during the recording is there.
        let content = shareable_content(Some(&interrupted))?;
        self.parts.find_greffier(&content);
        self.shareable = unsafe { content.displays() }.iter().collect();
        let screen = self.shareable.iter().find(|d| unsafe { d.displayID() } == id).ok_or("not a shareable screen")?;
        let filter = self.parts.filter(screen);
        completion(|b| unsafe { self.stream.updateContentFilter_completionHandler(&filter, Some(b)) }, "changement d'écran", Some(&interrupted))
    }
}

/// Greffier's own application among the shareable content's, by process.
fn greffier_in(content: &SCShareableContent) -> Option<Retained<SCRunningApplication>> {
    let pid = std::process::id() as i32;
    unsafe { content.applications() }.iter().find(|app| unsafe { app.processID() } == pid)
}

/// The latest frame scaled down to fit in [`PREVIEW_BOUNDS`], as RGBA; `None` unless it is NV12 in
/// video range, as configured.
fn preview_of(frame: &CVPixelBuffer) -> Option<(u32, u32, Vec<u8>)> {
    if CVPixelBufferGetPixelFormatType(frame) != kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange || CVPixelBufferGetPlaneCount(frame) != 2 {
        return None;
    }
    let (width, height) = (CVPixelBufferGetWidth(frame), CVPixelBufferGetHeight(frame));
    let size = preview::preview_size(width, height, PREVIEW_BOUNDS);
    if size.0 == 0 {
        return None;
    }
    // SAFETY: a read-only lock, as the encoder may read the same frame meanwhile; the planes are
    // read only while it is held.
    unsafe {
        if CVPixelBufferLockBaseAddress(frame, CVPixelBufferLockFlags::ReadOnly) != kCVReturnSuccess {
            return None;
        }
        let plane = |i: usize| -> Option<(&[u8], usize)> {
            let base = CVPixelBufferGetBaseAddressOfPlane(frame, i) as *const u8;
            let stride = CVPixelBufferGetBytesPerRowOfPlane(frame, i);
            (!base.is_null()).then(|| (std::slice::from_raw_parts(base, stride * CVPixelBufferGetHeightOfPlane(frame, i)), stride))
        };
        let rgba = match (plane(0), plane(1)) {
            (Some((luma, luma_stride)), Some((chroma, chroma_stride))) => preview::to_rgba(&Nv12 { width, height, luma, luma_stride, chroma, chroma_stride }, size),
            _ => None,
        };
        CVPixelBufferUnlockBaseAddress(frame, CVPixelBufferLockFlags::ReadOnly);
        rgba.map(|rgba| (size.0, size.1, rgba))
    }
}

/// The active screen among `screens` ([`following::focused_display`]); `None` if it cannot be told.
fn active_screen(screens: &[CGDirectDisplayID]) -> Option<CGDirectDisplayID> {
    let displays: Vec<(CGDirectDisplayID, Rect)> = screens.iter().map(|&id| (id, rect(CGDisplayBounds(id)))).collect();
    following::focused_display(&windows_on_screen(), frontmost_app(), &displays, pointer().and_then(screen_at))
}

/// The process of the frontmost app, if it can be known. NSWorkspace learns that another app came
/// to the front through notifications handled by the main thread's run loop: in the app, it runs;
/// in a process whose main thread does not run it (a test, a command-line tool), NSWorkspace keeps
/// the app that was frontmost when it was first asked, so it is not asked.
fn frontmost_app() -> Option<i32> {
    let main_loop_runs = CFRunLoop::main().is_some_and(|main| main.current_mode().is_some());
    if !main_loop_runs {
        return None;
    }
    NSWorkspace::sharedWorkspace().frontmostApplication().map(|app| app.processIdentifier())
}

/// The windows on screen, front to back, desktop left out (no permission needed: the titles, which
/// would need one, are not read).
fn windows_on_screen() -> Vec<Window> {
    let options = CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let Some(list) = CGWindowListCopyWindowInfo(options, kCGNullWindowID) else { return Vec::new() };
    // SAFETY: CGWindowListCopyWindowInfo returns an array of dictionaries with string keys.
    let list: CFRetained<CFArray<CFDictionary<CFString, CFType>>> = unsafe { CFRetained::cast_unchecked(list) };
    // SAFETY: immutable string constants.
    let (pid, layer, alpha, bounds) = unsafe { (kCGWindowOwnerPID, kCGWindowLayer, kCGWindowAlpha, kCGWindowBounds) };
    list.iter()
        .filter_map(|info| {
            let number = |key: &CFString| info.get(key)?.downcast::<CFNumber>().ok();
            let frame = info.get(bounds)?.downcast::<CFDictionary>().ok()?;
            let mut r = CGRect::default();
            // SAFETY: a dictionary representation of a CGRect, as the window list documents.
            unsafe { CGRectMakeWithDictionaryRepresentation(Some(&frame), &mut r) }.then_some(())?;
            Some(Window { pid: number(pid)?.as_i32()?, layer: number(layer)?.as_i64()?, alpha: number(alpha).and_then(|a| a.as_f64()).unwrap_or(1.0), bounds: rect(r) })
        })
        .collect()
}

fn rect(r: CGRect) -> Rect {
    Rect::new(r.origin.x, r.origin.y, r.size.width, r.size.height)
}

/// The pointer's position, in global screen coordinates (no permission needed).
fn pointer() -> Option<CGPoint> {
    CGEvent::new(None).map(|e| CGEvent::location(Some(&e)))
}

/// The screen under a point.
fn screen_at(point: CGPoint) -> Option<CGDirectDisplayID> {
    let (mut id, mut count) = (0, 0);
    let error = unsafe { CGGetDisplaysWithPoint(point, 1, &mut id, &mut count) };
    (error == CGError::Success && count > 0).then_some(id)
}

/// The connected (active) screens, the main one first.
fn connected_screens() -> Vec<CGDirectDisplayID> {
    let mut ids = [0; 16];
    let mut count = 0;
    let error = unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
    if error != CGError::Success {
        return Vec::new();
    }
    ids[..(count as usize).min(ids.len())].to_vec()
}

/// The real capture.
#[derive(Default)]
pub struct MacCapture {
    running: Option<Running>,
    /// The screen permission was requested during this launch: if it is still missing, it was
    /// denied (macOS asks only once).
    screen_requested: bool,
}

impl MacCapture {
    pub fn new() -> MacCapture {
        MacCapture::default()
    }
}

/// Waits up to `seconds` for ScreenCaptureKit's answer, or until `stop` says to give up: a late
/// answer then goes nowhere.
fn wait<T>(rx: mpsc::Receiver<T>, seconds: u64, what: &str, stop: Option<&dyn Fn() -> bool>) -> Result<T, String> {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        let slice = deadline.saturating_duration_since(Instant::now()).min(Duration::from_millis(10));
        match rx.recv_timeout(slice) {
            Ok(answer) => return Ok(answer),
            Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline => {
                if stop.is_some_and(|s| s()) {
                    return Err(format!("arrêt demandé ({what})"));
                }
            }
            Err(_) => return Err(format!("ScreenCaptureKit ne répond pas ({what})")),
        }
    }
}

/// The shareable content (the screens); fails if screen recording is not allowed.
fn shareable_content(stop: Option<&dyn Fn() -> bool>) -> Result<Retained<SCShareableContent>, String> {
    let (tx, rx) = mpsc::channel();
    let on_done = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
        let r = match unsafe { (Retained::retain(content), Retained::retain(error)) } {
            (Some(c), _) => Ok(SendRetained(c)),
            (None, Some(e)) => Err(e.localizedDescription().to_string()),
            (None, None) => Err("aucun contenu partageable".into()),
        };
        let _ = tx.send(r);
    });
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&on_done) };
    wait(rx, 10, "écrans", stop)?.map(|c| c.0)
}

/// Moves an object from one thread to another (the completion block → the app thread).
struct SendRetained<T>(Retained<T>);
unsafe impl<T> Send for SendRetained<T> {}

fn completion(call: impl FnOnce(&block2::DynBlock<dyn Fn(*mut NSError)>), what: &str, stop: Option<&dyn Fn() -> bool>) -> Result<(), String> {
    let (tx, rx) = mpsc::channel();
    let on_done = RcBlock::new(move |error: *mut NSError| {
        let _ = tx.send(unsafe { Retained::retain(error) }.map(|e| e.localizedDescription().to_string()));
    });
    call(&on_done);
    match wait(rx, 10, what, stop)? {
        None => Ok(()),
        Some(e) => Err(e),
    }
}

fn open_settings(section: &str) {
    let _ = std::process::Command::new("open").arg(format!("x-apple.systempreferences:com.apple.preference.security?{section}")).spawn();
}

impl Capture for MacCapture {
    fn permissions(&self) -> Permissions {
        let screen = if CGPreflightScreenCaptureAccess() {
            PermissionState::Granted
        } else if self.screen_requested {
            PermissionState::Denied
        } else {
            PermissionState::ToRequest
        };
        let micro = match unsafe { AVCaptureDevice::authorizationStatusForMediaType(AVMediaTypeAudio.expect("audio")) } {
            AVAuthorizationStatus::Authorized => PermissionState::Granted,
            AVAuthorizationStatus::NotDetermined => PermissionState::ToRequest,
            _ => PermissionState::Denied,
        };
        Permissions { screen, micro, mac_audio: screen }
    }

    fn request_permission(&mut self, permission: Permission) {
        match (permission, self.permissions().state(permission)) {
            (_, PermissionState::Granted) => {}
            (Permission::Screen | Permission::MacAudio, PermissionState::ToRequest) => {
                CGRequestScreenCaptureAccess();
                self.screen_requested = true;
            }
            (Permission::Screen | Permission::MacAudio, PermissionState::Denied) => open_settings("Privacy_ScreenCapture"),
            (Permission::Micro, PermissionState::ToRequest) => {
                let nothing = RcBlock::new(|_: Bool| {});
                unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(AVMediaTypeAudio.expect("audio"), &nothing) };
            }
            (Permission::Micro, PermissionState::Denied) => open_settings("Privacy_Microphone"),
        }
    }

    fn start(&mut self, request: CaptureRequest) -> Result<(), String> {
        if self.running.is_some() {
            return Err("une capture est déjà en cours".into());
        }
        let sources = request.sources;
        let content = shareable_content(None).map_err(|e| format!("Accès à l'écran impossible : {e}. Autorise Greffier dans Réglages Système › Confidentialité et sécurité › Enregistrement de l'écran et de l'audio du système, puis relance Greffier."))?;
        let screens = unsafe { content.displays() };
        // The active screen (if the screen is recorded), else the main screen, else any.
        let shown = |id: Option<CGDirectDisplayID>| screens.iter().find(|d| Some(unsafe { d.displayID() }) == id);
        let active = if sources.screen { shown(active_screen(&connected_screens())) } else { None };
        let screen: Retained<SCDisplay> = active.or_else(|| shown(Some(CGMainDisplayID()))).or_else(|| screens.firstObject()).ok_or("aucun écran à enregistrer")?;
        let id = unsafe { screen.displayID() };
        let main = CGMainDisplayID();
        let size = |id: CGDirectDisplayID| (CGDisplayPixelsWide(id), CGDisplayPixelsHigh(id));
        let others: Vec<(usize, usize)> = screens.iter().map(|d| unsafe { d.displayID() }).filter(|d| *d != main).map(size).collect();
        let (width, height) = frame_size(size(main), &others);

        let writer = Writer::new(&request.file, sources.screen.then_some((width, height)))?;
        let (wake, woken) = mpsc::channel();
        let shared = Arc::new(Shared {
            state: Mutex::new(State { writer: Some(writer), mixer: Mixer::new(sources.micro, sources.mac_audio), error: None }),
            duration: AtomicU64::new(0),
            micro: AtomicU32::new(0),
            mac_audio: AtomicU32::new(0),
            screen: sources.screen,
            audio: sources.micro || sources.mac_audio,
            stopped: AtomicBool::new(false),
            broken: AtomicBool::new(false),
            source_lost: AtomicBool::new(false),
            quit: AtomicBool::new(false),
            wake,
            latest: Mutex::new(Latest::default()),
        });
        let output = Output::new(shared.clone());
        unsafe {
            let config = SCStreamConfiguration::new();
            if sources.screen {
                config.setWidth(width);
                config.setHeight(height);
                config.setMinimumFrameInterval(CMTime::new(1, FRAMES_PER_SECOND));
                // The frame size is the largest screen's: every screen the stream shows is scaled
                // (up or down) to fit in it, with black bars, never stretched.
                config.setScalesToFit(true);
                config.setPreservesAspectRatio(true);
            } else {
                // ScreenCaptureKit wants a screen: one tiny frame per second, ignored.
                config.setWidth(2);
                config.setHeight(2);
                config.setMinimumFrameInterval(CMTime::new(1, 1));
            }
            // NV12 in video range, BT.709: what the preview's conversion assumes ([`crate::preview`]).
            // Left unset (the configuration's matrix is then null), ScreenCaptureKit already gave
            // BT.709: the recordings made before it was set are tagged BT.709, video range. Set, so
            // that the assumption cannot drift; the recording's colours are unchanged.
            config.setPixelFormat(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
            config.setColorMatrix(kCGDisplayStreamYCbCrMatrix_ITU_R_709_2);
            config.setShowsCursor(true);
            config.setQueueDepth(8);
            config.setCapturesAudio(sources.mac_audio);
            config.setSampleRate(SAMPLE_RATE as isize);
            config.setChannelCount(2);
            config.setExcludesCurrentProcessAudio(true);
            config.setCaptureMicrophone(sources.micro);

            let queue = DispatchQueue::new("io.github.fredealexandre.greffier.capture", None);
            let mut kinds = vec![SCStreamOutputType::Screen];
            if sources.mac_audio {
                kinds.push(SCStreamOutputType::Audio);
            }
            if sources.micro {
                kinds.push(SCStreamOutputType::Microphone);
            }
            let (watcher, hand_over) = Watcher::spawn(woken).map_err(|e| format!("La capture ne démarre pas : {e}"))?;
            let mut parts = StreamParts { config, output: output.clone(), queue: queue.clone(), kinds, greffier: None };
            parts.find_greffier(&content);
            let stream = parts.open(&screen, None).map_err(|e| format!("La capture ne démarre pas : {e}"))?;
            let watch = Watch {
                parts,
                stream,
                shared: shared.clone(),
                follow: sources.screen,
                follower: Follower::new(id),
                start: Instant::now(),
                screens: Vec::new(),
                shareable: screens.iter().collect(),
                lost: None,
                tried: Vec::new(),
            };
            if let Err(mpsc::SendError(SendWatch(watch))) = hand_over.send(SendWatch(watch)) {
                watch.stream.stopCaptureWithCompletionHandler(None);
                return Err("La capture ne démarre pas : fil de surveillance des écrans perdu".into());
            }
            self.running = Some(Running { shared, queue, _output: output, watcher });
        }
        Ok(())
    }

    fn poll(&mut self, _elapsed: f64) -> CaptureState {
        let Some(c) = &self.running else { return CaptureState::default() };
        let p = &c.shared;
        // macOS cut the stream (screen unplugged, permission revoked…): the core finishes the file.
        let error = if p.broken.load(Ordering::Relaxed) {
            let detail = p.state.lock().ok().and_then(|e| e.error.clone()).unwrap_or_default();
            Some(format!("La capture s'est arrêtée : {detail}"))
        } else {
            None
        };
        CaptureState {
            duration: f64::from_bits(p.duration.load(Ordering::Relaxed)),
            levels: Levels { micro: f32::from_bits(p.micro.load(Ordering::Relaxed)), mac_audio: f32::from_bits(p.mac_audio.load(Ordering::Relaxed)) },
            error,
        }
    }

    fn preview(&mut self, after: u64) -> Option<PreviewFrame> {
        let shared = &self.running.as_ref()?.shared;
        if !shared.screen {
            return None;
        }
        // Only a reference is copied under the lock; the conversion runs without it.
        let (frame, sequence) = {
            let latest = shared.latest.lock().ok()?;
            (latest.frame.clone()?, latest.sequence)
        };
        if sequence <= after {
            return None;
        }
        let (width, height, rgba) = preview_of(&frame.0)?;
        Some(PreviewFrame { width, height, rgba, sequence })
    }

    fn stop(&mut self) -> Result<f64, String> {
        let c = self.running.take().ok_or("aucune capture en cours")?;
        // No more screen changes or restarts while the stream stops.
        let stop = match c.watcher.stop(&c.shared) {
            Some(stream) => completion(|b| unsafe { stream.stopCaptureWithCompletionHandler(Some(b)) }, "arrêt", None),
            None => Err("le fil de surveillance des écrans a perdu le flux".into()),
        };
        // The last samples already in the queue go through, then nothing more.
        let shared = c.shared.clone();
        let (tx, rx) = mpsc::channel();
        c.queue.exec_sync(move || {
            shared.stopped.store(true, Ordering::Relaxed);
            let mut state = shared.state.lock().expect("capture state");
            let state = &mut *state;
            let mut writer = state.writer.take();
            if let (Some(e), Some(block)) = (writer.as_mut(), state.mixer.drain()) {
                e.audio(&block);
            }
            let _ = tx.send((writer, state.error.take()));
        });
        let (writer, error) = rx.recv().map_err(|_| "capture perdue")?;
        // The preview's frame goes back to ScreenCaptureKit with the stream.
        if let Ok(mut latest) = c.shared.latest.lock() {
            latest.frame = None;
        }
        let writer = writer.ok_or("capture déjà arrêtée")?;
        let duration = writer.finish();
        if let Err(e) = &stop {
            eprintln!("greffier-capture: stopping the stream: {e}");
        }
        if let Some(e) = error {
            eprintln!("greffier-capture: the stream had stopped: {e}");
        }
        duration
    }
}

#[cfg(test)]
mod tests {
    use super::{frame_size, image_size};

    #[test]
    fn frames_fit_in_1920_x_1080_keeping_aspect_ratio_and_even_dimensions() {
        // 1080p: the screen fits in 1920 × 1080, aspect ratio kept.
        assert_eq!(image_size(2880, 1800), (1728, 1080), "16:10");
        assert_eq!(image_size(3024, 1964), (1662, 1080));
        assert_eq!(image_size(5120, 2880), (1920, 1080), "16:9");
        assert_eq!(image_size(3440, 1440), (1920, 804), "very wide: the width is the limit");
        // A smaller screen keeps its size, made even.
        assert_eq!(image_size(1920, 1080), (1920, 1080));
        assert_eq!(image_size(1512, 983), (1512, 982));
    }

    #[test]
    fn the_frame_is_the_largest_screens_whatever_screen_the_recording_starts_on() {
        // A single screen: its own size, as before.
        assert_eq!(frame_size((2880, 1864), &[]), (1668, 1080));
        assert_eq!(frame_size((1512, 982), &[]), (1512, 982));
        // This Mac: the built-in Retina screen and a 1440p external one.
        assert_eq!(frame_size((2880, 1864), &[(2560, 1440)]), (1920, 1080));
        // A smaller external screen does not shrink the frame.
        assert_eq!(frame_size((2880, 1864), &[(1280, 1024)]), (1668, 1080));
        // A portrait screen is tall but small once fitted in 1080p.
        assert_eq!(frame_size((1512, 982), &[(1080, 1920)]), (1512, 982));
        // The largest of several by area, not by width: 1728 × 1080 beats the ultra-wide 1920 × 804.
        assert_eq!(frame_size((1280, 800), &[(1920, 1200), (1600, 900), (3440, 1440)]), (1728, 1080));
        // A tie: the main screen's shape.
        assert_eq!(frame_size((1080, 1080), &[(1620, 720)]), (1080, 1080));
        assert_eq!(frame_size((1620, 720), &[(1080, 1080)]), (1620, 720));
    }
}
