//! Greffier — the UI (Rune). It reads the core's state (`greffier_core`) and sends it commands.
//! The core reads the recordings of the recordings folder chosen at first launch and processes them
//! with the real adapters (whisper.cpp, the `claude` CLI…). The resources (models, private
//! Python, `claude` CLI) live in `~/Library/Application Support/Greffier`.
//!
//! `cargo run` opens the window. `cargo run -- --snap out.png --scene meeting` renders a scene
//! headless (`--list-scenes` for the list): headless, the app starts from the prototype's fake
//! data, never from the recordings folder. `GREFFIER_FOLDER=… cargo run` opens another recordings
//! folder for a single launch (`GREFFIER_APP_FOLDER=…` another app folder). `cargo run -- list`
//! and the other commands never reach this library: `main.rs` hands them to `greffier-cli`.
//!
//! The live app is also the Greffier process the command line talks to (ADR 0006,
//! `command_line.rs`): it holds the app folder's lock (a second launch asks it to show its window
//! and exits) and answers on `greffier.sock` there, each request on the UI thread as the user's
//! own action. `greffier --background`, as the command line launches it, starts without a window
//! nor Dock icon (the menu bar icon shows the progress); opening it shows the window of the same
//! process, and until then it quits on its own after 5 minutes idle (`GREFFIER_IDLE_QUIT`
//! seconds). Headless runs, scenes and the tests driving [`spec`] never take the lock nor listen.

#![forbid(unsafe_code)]

mod command_line;
mod import;
mod speakers;
mod recording;
mod overlays;
mod pages;
pub mod preview;
mod record_shortcut;
mod redo;
mod settings;
mod sidebar;
mod watch;
mod timeline;
pub mod viewport;
mod title;
mod trim;
mod ui;
mod check;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rune::{AppHandle, AppSpec, Chrome, Cx, El, FileDialogOptions, Key, KeyEvent, MediaSource, Player, PlayerState, PointerPress, Shortcut, ShortcutError, ShortcutId, Spring, TextEdit, Tx, Waker};
use rune_kit::shell::{self, PaneMotion, PaneState, SidebarToggle, SplitView};
use rune_kit::{ControlSize, Kit, ShortcutRecorderState};

use greffier_cli::server::{IDLE_QUIT, IdlePolicy, Listener};
use greffier_menubar::login::{self, LoginItem};
use greffier_menubar::presence::{self, Step};
use greffier_menubar::{AppMenu, Choice, MenubarIcon};
use greffier_capture::sleep::KeepAwake;
use greffier_core::adapters::{PermissionState, Permissions, ResourceState};
use greffier_core::fake::FakeResources;
use greffier_core::{Command, Stage, Event, Greffier, RecordingId, Rejection, Recording, Role, demo, lexicon};

use record_shortcut::RecordShortcut;
pub use record_shortcut::{Registrar, Registration};
pub use sidebar::{Folds, Period, Place, period, place};
pub use check::Target;
pub use command_line::{IDLE_QUIT_VARIABLE, Launch, idle_quit_delay, run};
pub use viewport::Viewport;
pub use greffier_menubar::AppChoice;

pub const SPEEDS: [f64; 3] = [1.0, 1.5, 2.0];

#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    /// First launch: choose the recordings folder.
    Welcome,
    Overview,
    Capture,
    Recording(RecordingId),
    Settings,
    /// First launch: download and check the resources.
    Installation,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tab {
    Summary,
    Transcript,
    Doubts,
    Speakers,
    Info,
}

pub const TABS: [Tab; 5] = [Tab::Summary, Tab::Transcript, Tab::Doubts, Tab::Speakers, Tab::Info];

pub struct Toast {
    pub text: String,
    pub recording: Option<RecordingId>,
    pub until: f64,
    /// Something failed: shown as an error, not as a success.
    pub error: bool,
}

pub struct App {
    /// The core: recordings, capture, processing queue. Only changed through commands.
    pub core: Greffier,
    pub sidebar: PaneState,
    pub page: Page,
    pub tab: Tab,
    pub pos: f64,
    pub playing: bool,
    pub speed: usize,
    pub follow: bool,
    pub current: Option<usize>,
    pub followed: Option<usize>,
    /// The stretch of the open recording the timeline shows (zoom and pan).
    pub timeline: Viewport,
    /// The timeline's view as of the last `poll`: the view differs from it in the frame that
    /// moves it, whose timeline then lands at once (`timeline::view`).
    pub timeline_drawn: Viewport,
    /// The user is dragging playback on the timeline: it does not page along meanwhile.
    pub scrubbing: bool,
    /// Which wheel deltas pan the timeline: a swipe it took pans to its end.
    pub timeline_swipe: viewport::Swipe,
    /// Frames since the Transcript tab opened (the list must exist before it can scroll).
    pub transcript_frames: u32,
    /// Phase of the capture animation (pulse, levels).
    pub rec_phase: f64,
    /// The capture page's preview of the recorded screen.
    pub preview: preview::Preview,
    /// Correcting a speaker's name or merging a speaker, in the Speakers tab.
    pub picking: Option<speakers::Picking>,
    pub toast: Option<Toast>,
    pub clock: f64,
    pub last: Option<f64>,
    /// Which of the sidebar's sections and months are collapsed (remembered across launches).
    pub folds: sidebar::Folds,
    /// How many recordings each expanded month of « Plus tôt » lists, beyond the first
    /// [`sidebar::MONTH_PAGE`] (« Afficher plus »), by (year, month).
    pub shown: std::collections::HashMap<(i32, u8), usize>,
    /// ⌘K search: open when `Some`.
    pub search: Option<TextEdit>,
    /// Right-click menu on a recording in the sidebar.
    pub menu: Option<(RecordingId, PointerPress)>,
    pub confirm_delete: Option<RecordingId>,
    /// Full-screen video (the window also goes macOS full screen).
    pub fullscreen: bool,
    /// The open recording's media, when its folder has one. Without it (fake data), playback
    /// is simulated.
    pub video: Option<(RecordingId, Player)>,
    /// Wakes the UI when the video loads, ends or fails.
    pub waker: Option<Waker>,
    /// The chosen recordings folder (`None` for the prototype's fake data).
    pub folder: Option<PathBuf>,
    /// First launch: nothing but choosing the recordings folder until it is done (no capture
    /// may go into a folder that was not chosen).
    pub needs_folder: bool,
    /// The last problem with the recordings folder, shown in the settings.
    pub folder_error: Option<String>,
    /// To register (and unregister) the global shortcuts once the app is running.
    pub handle: Option<AppHandle<App>>,
    /// The global shortcut that starts and stops the capture (configurable): the settings field,
    /// and what is registered of it.
    pub shortcut: ShortcutRecorderState,
    pub record_shortcut: RecordShortcut<Registration>,
    /// Registers the capture shortcut system-wide: the app handle once the app runs; a fake in
    /// the tests.
    pub shortcuts: Option<Box<dyn Registrar<Id = Registration>>>,
    /// ⌘M adds a marker from anywhere, for the duration of the capture.
    pub marker_id: Option<ShortcutId>,
    /// Why the capture did not start (permission, source…).
    pub record_error: Option<String>,
    /// The recordings shorter than a minute offered for deletion, oldest first: the question is
    /// asked about each in turn. The core does not process one until it is kept
    /// ([`App::keep_short_recording`]).
    pub short_recordings: Vec<RecordingId>,
    /// What the lexicon contains, for the settings.
    pub lexicon: lexicon::Overview,
    /// The lexicon's people: the names offered in one click to name a speaker.
    pub people: Vec<String>,
    /// Reports changes made in the recordings folder outside the app.
    pub watch: Option<watch::FolderWatch>,
    /// The import window, open when `Some`.
    pub import: Option<import::Draft>,
    /// The recording just imported: we ask when to start its processing, once its trim is settled
    /// (see [`App::process_question`]).
    pub process_imported: Vec<RecordingId>,
    /// Where the user moved the end of a recording's trim (the timeline's handle), by recording,
    /// until the trim succeeds or is declined.
    pub moved_trim_ends: std::collections::HashMap<RecordingId, f64>,
    /// While the trim's handle is dragged: its recording, and the end moved before the drag (to
    /// put back if the drag is cancelled).
    pub trim_grab: Option<(RecordingId, Option<f64>)>,
    /// The menu bar icon (window only, installed at launch).
    pub menu_bar: Option<MenubarIcon>,
    /// The application menu, the menu bar's « Greffier » menu (window only, installed at launch).
    pub app_menu: Option<AppMenu>,
    /// The « Changer le titre » window, open when `Some`.
    pub rename: Option<title::Renaming>,
    /// The « Refaire la transcription » window, open when `Some`.
    pub redo_transcription: Option<redo::RedoTranscription>,
    /// The Transcript tab's « Refaire… » menu, open.
    pub redo_menu: bool,
    /// The keep-awake assertion, held during a capture or processing (window only).
    pub awake: Option<KeepAwake>,
    /// The passage to check selected with the keyboard (see `check::selected`).
    pub doubt: usize,
    /// The manual correction in progress (passage to check or utterance).
    pub correction: Option<check::Correction>,
    /// « Écouter » on a passage: playback stops at the end of its excerpt.
    pub listen_until: Option<f64>,
    /// The macOS permissions as last drawn (sources, then notifications), to redraw the page
    /// when an answer to a macOS prompt or a change in System Settings changes them.
    pub permissions_shown: Option<(Permissions, Option<PermissionState>)>,
    /// The app runs in its window and talks to macOS: notifications, keep-awake, Finder, the
    /// remembered settings. False headless (scenes) and in tests ([`App::with_core`]).
    pub live: bool,
    /// The notification permission, for the permissions card: macOS's when live, none otherwise
    /// (the tests bring their own).
    pub notifications: Option<Box<dyn NotificationPermission>>,
    /// Started by the command line without a window (`--background`): no Dock icon until the
    /// window shows ([`App::show_window`]).
    pub background: bool,
    /// When an app started in the background quits on its own.
    pub idle: IdlePolicy,
    /// The socket the command line talks to (live only).
    listener: Option<Listener>,
    /// Greffier as a login item of macOS (« Ouvrir Greffier au démarrage du Mac »): macOS's in
    /// the live installed app, none otherwise (a sandboxed build, the tests bring their own).
    pub login_item: Option<Box<dyn LoginItem>>,
    /// The login item's status as last drawn in the settings (read again while they show).
    pub login_shown: Option<login::Status>,
    /// When the login item's status was last read (`clock`): an XPC call, once a second at most.
    login_read_at: f64,
    /// Why the login item could not be changed.
    pub login_error: Option<String>,
    /// Whether a capture runs, for macOS's « may Greffier quit? », which can't wait for the UI
    /// thread (`presence::guard_quit`). Follows the core ([`App::follow_core`]).
    pub capturing_now: Arc<AtomicBool>,
}

/// macOS's notifications: their permission, and posting « Bilan prêt » or « Fin de réunion
/// détectée » when Greffier is not in front.
pub trait NotificationPermission {
    /// Where it stands; `None` when the app cannot post (only the installed app can).
    fn state(&self) -> Option<PermissionState>;
    /// The macOS prompt, or Greffier's page in System Settings › Notifications once refused.
    fn request(&self);
    /// Greffier is the app in front: what it would notify, its window already shows.
    fn app_focused(&self) -> bool;
    /// Posts a notification; one with the same id replaces it.
    fn post(&self, notification: &rune_notify::Notification);
}

/// macOS's notification permission.
struct MacNotifications;

impl NotificationPermission for MacNotifications {
    fn state(&self) -> Option<PermissionState> {
        rune_notify::available().then(greffier_capture::notifications::state)
    }
    fn request(&self) {
        greffier_capture::notifications::request();
    }
    fn app_focused(&self) -> bool {
        rune_notify::app_focused()
    }
    fn post(&self, notification: &rune_notify::Notification) {
        rune_notify::post(notification);
    }
}

impl App {
    pub fn recording(&self) -> Option<&Recording> {
        match self.page {
            Page::Recording(id) => self.core.recording(id),
            _ => None,
        }
    }
    /// A window is open over the page: the page's shortcuts, ⌘ ones included, wait until it
    /// closes.
    pub fn window_open(&self) -> bool {
        self.search.is_some()
            || self.rename.is_some()
            || self.import.is_some()
            || self.process_question().is_some()
            || self.confirm_delete.is_some()
            || !self.short_recordings.is_empty()
            || self.redo_transcription.is_some()
    }
    /// A text field is open: letters, space and arrows are typing, even after a click elsewhere
    /// took the field's focus, so no single-key shortcut of the page fires. Every field of the
    /// app belongs here.
    pub fn text_field_open(&self) -> bool {
        self.search.is_some() || self.rename.is_some() || self.import.is_some() || self.correction.is_some() || speakers::naming_shown(self)
    }
    /// The open recording's video.
    pub fn player(&self) -> Option<&Player> {
        match (self.page, &self.video) {
            (Page::Recording(id), Some((vid, p))) if id == *vid => Some(p),
            _ => None,
        }
    }
    /// The open recording's duration: that of its files, otherwise that of the video.
    pub fn duration(&self) -> f64 {
        let d = self.recording().map_or(0.0, |m| m.duration);
        if d > 0.0 { d } else { self.player().and_then(Player::duration).unwrap_or(0.0) }
    }
    /// Sends a command to the core and acts on its events.
    pub fn command(&mut self, c: Command) {
        if let Err(rejection) = self.try_command(c) {
            eprintln!("greffier: {rejection}");
        }
    }
    fn try_command(&mut self, c: Command) -> Result<(), Rejection> {
        let events = self.core.execute(c);
        self.follow_core();
        self.handle(events?);
        Ok(())
    }
    fn handle(&mut self, events: Vec<Event>) {
        for e in events {
            match e {
                Event::RecordingCaptured(id) => self.open(id),
                Event::CaptureInterrupted { recording, message } => {
                    eprintln!("greffier: {message}");
                    self.register_marker_shortcut(false);
                    self.open(recording);
                    self.toast = Some(Toast { text: "Enregistrement interrompu : ce qui a été capturé est gardé.".into(), recording: Some(recording), until: self.clock + 8.0, error: false });
                    self.show_window();
                }
                Event::DeletionProposed(id) => self.short_recordings.push(id),
                Event::RecordingImported(id) => self.imported(id),
                Event::TrimProposed { recording, end } => self.trim_proposed(recording, end),
                Event::Trimmed(id) => self.trimmed(id),
                Event::TrimFailed { recording, message } => self.trim_failed(recording, &message),
                Event::NoEndFound(id) => self.no_end_found(id, None),
                Event::EndSearchFailed { recording, message } => self.no_end_found(recording, Some(&message)),
                Event::SummaryReady { recording, title } => {
                    if self.page == Page::Recording(recording) {
                        self.command(Command::MarkRead(recording));
                    }
                    self.toast = Some(Toast { text: format!("Bilan prêt : {title}"), recording: Some(recording), until: self.clock + 6.0, error: false });
                    self.notify_summary(recording);
                }
                Event::StageDone { stage: Stage::Review, .. } if self.live => {
                    // The review may have added to the lexicon.
                    self.lexicon = self.core.lexicon();
                    self.people = self.core.people();
                }
                Event::StageFailed { message, .. } | Event::WriteFailed { message, .. } => eprintln!("greffier: {message}"),
                Event::ResourcesInstalled => {
                    self.toast = Some(Toast { text: "Ressources installées : Greffier est prêt.".into(), recording: None, until: self.clock + 6.0, error: false });
                }
                Event::InstallationFailed(message) => eprintln!("greffier: resource installation: {message}"),
                Event::RecordingDisappeared(id) => self.forget(id),
                Event::RecordingReread(id) if self.page == Page::Recording(id) => {
                    // The utterances and speakers may have changed.
                    self.picking = None;
                    self.current = self.recording().and_then(|m| m.utterance_at(self.pos));
                    if self.video.is_none() {
                        self.load_video(id);
                    }
                }
                _ => {}
            }
        }
    }
    /// Opens the lexicon in the default text editor (not live: does nothing).
    pub fn open_lexicon(&mut self) {
        if !self.live {
            return;
        }
        let Some(path) = settings::lexicon_path() else { return };
        if let Err(e) = std::process::Command::new("/usr/bin/open").arg("-t").arg(&path).spawn() {
            eprintln!("greffier: opening the lexicon: {e}");
        }
    }
    pub fn open(&mut self, id: RecordingId) {
        if self.page != Page::Recording(id) {
            self.page = Page::Recording(id);
            self.redo_menu = false;
            self.pos = 0.0;
            self.playing = false;
            self.current = None;
            self.followed = None;
            // `timeline_drawn` stays as drawn: a zoomed view giving way to the new recording's whole
            // one is a view move, so the timeline lands at once rather than morphing.
            self.timeline = Viewport::FULL;
            self.scrubbing = false;
            self.timeline_swipe = viewport::Swipe::default();
            self.picking = None;
            self.doubt = 0;
            self.correction = None;
            self.tab = Tab::Summary;
            self.fullscreen = false;
            self.load_video(id);
        }
        if self.core.recording(id).is_some_and(|m| m.is_new) {
            self.command(Command::MarkRead(id));
        }
    }
    /// The macOS « Bilan prêt » notification, when the app is not in front (otherwise it already
    /// has its toast). A click opens the recording (`open_folder_named`), found by its folder: the
    /// id does not survive an app restart. Only the installed app can post.
    fn notify_summary(&self, id: RecordingId) {
        let Some(m) = self.core.recording(id) else { return };
        self.notify(rune_notify::Notification::new(format!("summary:{}", m.folder_name), "Bilan prêt").body(recording::display_title(m, true)).info("folder", m.folder_name.clone()));
    }
    /// Posts `notification` when Greffier is not in front: its window would show it already.
    /// Clicked, a notification carrying a `folder` opens that recording.
    pub(crate) fn notify(&self, notification: rune_notify::Notification) {
        if let Some(n) = &self.notifications
            && !n.app_focused()
        {
            n.post(&notification);
        }
    }
    /// Opens the recording whose folder has this name (click on a notification).
    pub fn open_folder_named(&mut self, name: &str) {
        if let Some(id) = self.core.recordings().iter().find(|r| r.folder_name == name).map(|r| r.id) {
            self.open(id);
        }
    }
    pub fn open_at(&mut self, id: RecordingId, t: f64) {
        self.open(id);
        self.seek(t);
    }
    /// Closes the player, then tells the core that nothing plays the media any more: files that
    /// still bear their old names may then be renamed.
    fn close_video(&mut self) {
        self.video = None;
        self.core.media_closed();
    }
    /// Opens the recording's media, sound on, if there is one. A media without a picture
    /// (an imported `.wav`, `.mp3`, `.m4a`…) plays as audio: the video player would fail on it.
    fn load_video(&mut self, id: RecordingId) {
        self.close_video();
        let Some(m) = self.core.recording(id) else { return };
        if !m.files.contains(&Role::Media) {
            return;
        }
        let Some(file) = self.core.media_to_play(id) else { return };
        let player = if greffier_core::folder::has_picture(&file) { Player::file(file) } else { Player::audio(file) };
        player.set_muted(false);
        player.set_rate(SPEEDS[self.speed] as f32);
        if let Some(w) = &self.waker {
            player.set_waker(w.clone());
        }
        self.video = Some((id, player));
    }
    pub fn seek(&mut self, t: f64) {
        self.listen_until = None;
        self.pos = t.clamp(0.0, self.duration());
        if let Some(p) = self.player() {
            p.seek(self.pos);
        }
        self.current = self.recording().and_then(|m| m.utterance_at(self.pos));
        self.reveal_on_timeline(self.pos);
    }
    pub fn seek_and_play(&mut self, t: f64) {
        self.seek(t);
        self.play();
    }
    /// Moves playback `by` seconds, from the −10 s and +10 s buttons. A click leaves nothing
    /// focused, so Space plays or pauses at once rather than pressing the button again; pressed
    /// with Space, the button keeps focus and Space skips again.
    pub fn skip(&mut self, by: f64, tx: &mut Tx) {
        self.seek(self.pos + by);
        if !tx.by_keys() {
            tx.blur();
        }
    }
    fn play(&mut self) {
        // A video the player cannot open ignores `play`: say why rather than flicker.
        if let Some(PlayerState::Failed(e)) = self.player().map(Player::state) {
            eprintln!("greffier: video: {e}");
            self.toast = Some(Toast { text: "Impossible de lire le média de cet enregistrement.".into(), recording: None, until: self.clock + 8.0, error: true });
            return;
        }
        if let Some(p) = self.player() {
            p.play();
        }
        self.playing = true;
        // Playback starts in view: the timeline then pages along (`Viewport::follow`).
        self.reveal_on_timeline(self.pos);
    }
    fn pause(&mut self) {
        self.listen_until = None;
        if let Some(p) = self.player() {
            p.pause();
        }
        self.playing = false;
    }
    pub fn toggle_play(&mut self) {
        if !self.recording().is_some_and(recording::playable) {
            return;
        }
        if self.playing {
            self.pause();
        } else {
            self.play();
        }
    }
    pub fn set_speed(&mut self, i: usize) {
        self.speed = i;
        if let Some(p) = self.player() {
            p.set_rate(SPEEDS[i] as f32);
        }
    }
    /// Reads the recordings of a recordings folder and remembers it for later launches.
    pub fn use_folder(&mut self, dir: PathBuf) {
        if self.core.busy() {
            self.folder_error = Some("Impossible de changer de dossier pendant un enregistrement ou un traitement.".into());
            return;
        }
        if let Err(e) = settings::choose_recordings_folder(&dir) {
            self.folder_error = Some(e);
            return;
        }
        let settings = self.core.settings().clone();
        // The player belongs to the previous folder's recording: it must not follow a recording of
        // the new folder that has the same id.
        self.video = None;
        self.playing = false;
        self.core = real_core(&dir, true);
        self.command(Command::ChangeSettings(settings));
        self.folder = Some(dir);
        self.watch_folder();
        self.needs_folder = false;
        self.follow_core();
        self.folder_error = None;
        if self.page == Page::Welcome && resources_missing(&self.core) {
            self.page = Page::Installation;
        } else if matches!(self.page, Page::Welcome | Page::Recording(_)) {
            self.page = Page::Overview;
        }
    }
    /// The macOS folder picker, to choose the recordings folder.
    pub fn pick_folder(&mut self, tx: &mut Tx) {
        let directory = self.folder.clone().or_else(|| settings::suggested_folder().parent().map(Path::to_path_buf));
        let options = FileDialogOptions { title: "Dossier d'enregistrements".into(), directory, ..Default::default() };
        tx.open_folder(options, |s: &mut App, answer, _| match answer {
            Ok(Some(dir)) => s.use_folder(dir),
            Ok(None) => {}
            Err(e) => s.folder_error = Some(e.to_string()),
        });
    }
    pub fn recorded(&self) -> bool {
        self.core.capture().is_some()
    }
    /// The capture page shows the recorded screen: a capture of the screen, its page open, the
    /// window seen (always, headless): not hidden or closed (Rune), not minimized or wholly
    /// covered (AppKit's occlusion, which Rune does not tell).
    pub fn preview_shown(&self) -> bool {
        self.page == Page::Capture
            && self.core.capture().is_some_and(|r| r.sources.screen)
            && (!self.live || self.handle.as_ref().is_none_or(rune::AppHandle::is_visible) && greffier_menubar::window_seen())
    }
    /// Greffier lives in the menu bar and has a window and a Dock icon only when asked for
    /// ([`presence::step`]): carries out what follows `event`. The Dock icon follows the window
    /// ([`presence::window_wanted`], before Rune shows the window later in this turn), and the app
    /// comes in front with it, or gives the activation back without it. On the UI thread.
    fn present(&mut self, event: presence::Event) -> Step {
        let step = presence::step(event);
        match step {
            Step::ShowWindow => {
                self.window_shown();
                if self.live {
                    presence::window_wanted(true);
                }
                if let Some(h) = &self.handle {
                    h.open();
                }
            }
            Step::MenuBarOnly if self.live => presence::window_wanted(false),
            Step::MenuBarOnly | Step::Nothing => {}
        }
        step
    }
    /// Whether Greffier may quit now, as the user asks ([`presence::quit_allowed`]); if not, says
    /// why. The menu bar icon's « Quitter Greffier » is greyed out during a capture; the
    /// application menu's stays active so that ⌘Q gets here and is answered.
    fn may_quit(&mut self) -> bool {
        let allowed = presence::quit_allowed(presence::QuitAsked::ByUser, self.recorded());
        if !allowed {
            self.quit_refused();
        }
        allowed
    }
    /// A quit refused during a capture ([`presence::quit_allowed`]): says why, in the window if
    /// it shows (⌘Q).
    pub fn quit_refused(&mut self) {
        self.toast = Some(Toast { text: "Arrête l'enregistrement avant de quitter Greffier.".into(), recording: None, until: self.clock + 5.0, error: true });
    }
    /// Greffier quits ([`presence::quit_allowed`] let it: no capture, or the session ends): the
    /// socket goes, and a capture still running stops, so that its recording is kept whole.
    pub fn quitting(&mut self) {
        self.listener = None;
        if self.recorded() {
            self.stop_capture();
        }
    }
    /// « Ouvrir Greffier au démarrage du Mac »: registers or unregisters the login item, or opens
    /// System Settings where it was turned off ([`login::toggle`], on its current status).
    pub fn toggle_login_item(&mut self) {
        let Some(item) = &self.login_item else { return };
        let done = match login::toggle(item.status()) {
            login::Action::Register => item.register(),
            login::Action::Unregister => item.unregister(),
            login::Action::OpenSystemSettings => {
                item.open_system_settings();
                Ok(())
            }
            login::Action::Nothing => Ok(()),
        };
        if let Err(e) = &done {
            eprintln!("greffier: login item: {e}");
        }
        self.login_error = done.err();
        self.login_shown = Some(item.status());
        self.login_read_at = self.clock;
    }
    /// The login item's status, for the settings switch: unavailable outside the live installed
    /// app.
    pub fn login_status(&self) -> login::Status {
        self.login_shown.unwrap_or(login::Status::Unavailable)
    }
    /// Installs the menu bar icon. Its choices do the same as the global shortcut, on the UI
    /// thread (`AppHandle::update`), like it.
    fn install_menu_bar(&mut self) {
        let Some(h) = self.handle.clone() else { return };
        self.menu_bar = MenubarIcon::new(move |choice| match choice {
            Choice::Start => h.update(|s: &mut App, _| if !s.recorded() { s.toggle_capture() }),
            Choice::Stop => h.update(|s: &mut App, _| if s.recorded() { s.toggle_capture() }),
            Choice::Open => h.update(|s: &mut App, _| s.show_window()),
            Choice::Quit => h.update(|s: &mut App, tx| s.quit(tx)),
        });
        self.show_menu_bar();
    }
    /// Puts Greffier's items in the application menu (the menu bar's « Greffier » menu). Its
    /// choices run on the UI thread (`AppHandle::update`), as the menu bar icon's.
    fn install_app_menu(&mut self) {
        let Some(h) = self.handle.clone() else { return };
        self.app_menu = AppMenu::install(self.menu_bar_state(), move |choice| h.update(move |s: &mut App, _| s.choose_in_app_menu(choice)));
    }
    /// A choice in the application menu. « Réglages… » opens the settings page, as the sidebar's
    /// « Réglages », and shows the window if it was closed (`show_window`, as the click on « Bilan
    /// prêt »). « Quitter Greffier » (⌘Q) quits as the menu bar icon's does, except during a
    /// capture: it then stays and says why ([`App::may_quit`]).
    pub fn choose_in_app_menu(&mut self, choice: AppChoice) {
        match choice {
            AppChoice::Settings => {
                self.page = Page::Settings;
                self.show_window();
            }
            AppChoice::Quit => {
                if self.may_quit()
                    && let Some(h) = &self.handle
                {
                    h.quit();
                }
            }
        }
    }
    /// What follows the core's state, after each command and each step of its time: the menu
    /// bar icon, the keep-awake assertion and the open recording's player.
    fn follow_core(&mut self) {
        self.capturing_now.store(self.recorded(), Ordering::Release);
        self.show_menu_bar();
        self.keep_awake();
        self.follow_media();
    }
    /// The open recording's player follows its media when the recording's folder is renamed
    /// (its title, from the summary or by hand, #42): the player opens its file by path when it
    /// needs it, so left on the old path it fails at the next « Lire ». Checked without touching
    /// the disk: the media is always in the recording's folder. Playback picks up where it was,
    /// playing or paused; after the end, from the beginning, as an ended player's next « Lire »
    /// does (put at the end without having ended, the new player would end again at once).
    fn follow_media(&mut self) {
        let Page::Recording(id) = self.page else { return };
        let Some(player) = self.player() else { return };
        let Some(folder) = self.core.recording_folder(id) else { return };
        if matches!(player.source(), MediaSource::File(file) if file.parent() == Some(folder.as_path())) {
            return;
        }
        let pos = if player.state() == PlayerState::Ended { 0.0 } else { player.time() };
        let playing = player.is_playing();
        self.load_video(id);
        if let Some(p) = self.player() {
            p.seek(pos);
            if playing {
                p.play();
            }
        }
    }
    /// The Mac does not sleep during a capture (nor does the screen) or a processing: the
    /// assertion follows [`Greffier::keep_mac_awake`] (taken again when the reason changes).
    fn keep_awake(&mut self) {
        let keep_awake = if self.live { self.core.keep_mac_awake() } else { None };
        if self.awake.as_ref().map(|a| (a.reason(), a.screen())) == keep_awake.map(|e| (e.reason, e.screen)) {
            return;
        }
        self.awake = None;
        if let Some(keep_awake) = keep_awake {
            match KeepAwake::new(keep_awake.reason, keep_awake.screen) {
                Ok(a) => self.awake = Some(a),
                Err(e) => eprintln!("greffier: {e}"),
            }
        }
    }
    /// Shows the capture state in the menu bar: its icon and the application menu.
    fn show_menu_bar(&mut self) {
        let state = self.menu_bar_state();
        if let Some(b) = &mut self.menu_bar {
            b.show(state);
        }
        if let Some(m) = &self.app_menu {
            m.show(state);
        }
    }
    /// What the menu bar icon and the application menu show: the capture, or none; and the
    /// recordings whose proposed end waits for an answer.
    pub fn menu_bar_state(&self) -> greffier_menubar::State {
        let waiting = self.core.recordings().iter().filter(|m| matches!(self.core.trim(m.id), Some(greffier_core::trim::TrimState::Proposed { .. }))).count();
        match self.core.capture() {
            Some(r) => greffier_menubar::State::Capturing { duration: r.duration, waiting },
            None => greffier_menubar::State::Ready { possible: !self.needs_folder, waiting },
        }
    }
    pub fn start_capture(&mut self) {
        if self.needs_folder {
            return;
        }
        if !self.recorded() {
            self.rec_phase = 0.0;
            self.record_error = self.try_command(Command::StartCapture).err().map(|r| r.to_string());
            if self.recorded() {
                self.register_marker_shortcut(true);
            } else {
                // Started from the menu bar or the shortcut with the window hidden: show why.
                self.show_window();
            }
        }
        if let Some((_, p)) = &self.video {
            p.pause();
        }
        self.playing = false;
        self.page = Page::Capture;
    }
    pub fn stop_capture(&mut self) {
        if self.recorded() {
            self.command(Command::StopCapture);
        }
        self.register_marker_shortcut(false);
    }
    pub fn toggle_capture(&mut self) {
        if self.recorded() { self.stop_capture() } else { self.start_capture() }
    }
    /// ⌘M from anywhere during the capture (given back to other apps when it stops).
    fn register_marker_shortcut(&mut self, on: bool) {
        let Some(h) = &self.handle else { return };
        match (on, self.marker_id) {
            (true, None) => match h.register_shortcut("cmd+m".parse().expect("cmd+m"), |s: &mut App, _| s.add_marker()) {
                Ok(id) => self.marker_id = Some(id),
                Err(e) => eprintln!("greffier: ⌘M for markers: {e}"),
            },
            (false, Some(id)) => {
                let _ = h.unregister_shortcut(id);
                self.marker_id = None;
            }
            _ => {}
        }
    }
    /// Registers the remembered global capture shortcut, at launch.
    pub fn register_record_shortcut(&mut self) {
        let shortcut = self.shortcut.shortcut().cloned();
        if let Err(e) = self.change_shortcut(shortcut.as_ref()) {
            eprintln!("greffier: shortcut {}: {e}", shortcut.map(|s| s.to_string()).unwrap_or_default());
            self.shortcut.mark_unregistered();
        }
    }
    /// Replaces the global capture shortcut and remembers it; keeps the old one (and
    /// remembers nothing) if the new one is refused.
    pub fn change_shortcut(&mut self, next: Option<&Shortcut>) -> Result<(), ShortcutError> {
        let r = self.shortcuts.as_deref().ok_or(ShortcutError::NotRunning)?;
        self.record_shortcut.change(r, next)?;
        // The field takes `next` only once this returns: remember `next`, not the field's value.
        self.save_settings_with(next);
        Ok(())
    }
    /// The settings field of the capture shortcut. Each press or key it handles may start or
    /// end a capture: the registration follows right after (`follow_shortcut_capture`).
    pub fn shortcut_field(&mut self) -> &mut ShortcutRecorderState {
        if let Some(h) = &self.handle {
            h.update_if(|s: &mut App, _| {
                s.follow_shortcut_capture();
                false
            });
        }
        &mut self.shortcut
    }
    /// Releases the global capture shortcut while the settings field captures one (its keys
    /// reach the field instead of starting a capture), and registers the field's value after.
    /// `shortcut_field` has the app handle run it after each press or key the field handles; the
    /// tests, without a handle, call it themselves.
    pub fn follow_shortcut_capture(&mut self) {
        let Some(r) = self.shortcuts.as_deref() else { return };
        let chosen = self.shortcut.shortcut().cloned();
        if let Err(e) = self.record_shortcut.follow_capture(r, self.shortcut.is_recording(), chosen.as_ref()) {
            eprintln!("greffier: shortcut {}: {e}", chosen.map(|s| s.to_string()).unwrap_or_default());
            self.shortcut.mark_unregistered();
        }
    }
    /// Remembers sources, automatic start and shortcut (not for the fake data).
    fn save_settings(&mut self) {
        let shortcut = self.shortcut.shortcut().cloned();
        self.save_settings_with(shortcut.as_ref());
    }
    /// [`App::save_settings`] with `shortcut` as the capture shortcut (`None`: none).
    fn save_settings_with(&self, shortcut: Option<&Shortcut>) {
        if !self.live || self.folder.is_none() && !self.needs_folder {
            return;
        }
        let shortcut = shortcut.map(|s| s.to_string()).unwrap_or_default();
        if let Err(e) = settings::remember_core_settings(self.core.settings(), &shortcut) {
            eprintln!("greffier: settings: {e}");
        }
    }
    pub fn process(&mut self, id: RecordingId) {
        self.command(Command::Process(id));
    }
    /// The short recording the question is about: the oldest one not answered yet.
    pub fn short_recording(&self) -> Option<RecordingId> {
        self.short_recordings.first().copied()
    }
    /// Answers « Garder » to the short recording question: the recording is kept, and processed if
    /// processing starts at stop. The question moves on to the next short recording, if any.
    pub fn keep_short_recording(&mut self) {
        if let Some(id) = self.short_recording() {
            self.short_recordings.remove(0);
            self.command(Command::KeepShortRecording(id));
        }
    }
    pub fn stop_processing(&mut self, id: RecordingId) {
        self.command(Command::StopProcessing(id));
    }
    /// Moves the recording to the trash (after confirmation); if the trash refuses, it stays and a
    /// toast says why.
    pub fn delete(&mut self, id: RecordingId) {
        self.confirm_delete = None;
        match self.try_command(Command::Delete(id)) {
            Ok(()) => self.forget(id),
            Err(rejection) => self.toast = Some(Toast { text: format!("Suppression impossible : {rejection}"), recording: Some(id), until: self.clock + 8.0, error: true }),
        }
    }
    /// Shows the recording's folder in the Finder (not live: does nothing).
    pub fn reveal(&mut self, id: RecordingId) {
        let Some(folder) = self.core.recording_folder(id) else { return };
        if !self.live {
            return;
        }
        if let Err(e) = std::process::Command::new("/usr/bin/open").arg("-R").arg(&folder).spawn() {
            eprintln!("greffier: show in Finder: {e}");
        }
    }
    /// Copies the summary, as written (Markdown), to the clipboard.
    pub fn copy_summary(&mut self, id: RecordingId, tx: &mut Tx) {
        let Some(m) = self.core.recording(id) else { return };
        if m.summary.trim().is_empty() {
            return;
        }
        tx.copy(m.summary.clone());
        self.toast = Some(Toast { text: "Bilan copié en Markdown.".into(), recording: Some(id), until: self.clock + 4.0, error: false });
    }
    /// The recording no longer exists (deleted in or outside the app): leave its page.
    fn forget(&mut self, id: RecordingId) {
        if self.video.as_ref().is_some_and(|(v, _)| *v == id) {
            self.close_video();
        }
        if self.page == Page::Recording(id) {
            self.page = Page::Overview;
            self.playing = false;
        }
        if self.menu.is_some_and(|(m, _)| m == id) {
            self.menu = None;
        }
        if self.confirm_delete == Some(id) {
            self.confirm_delete = None;
        }
        if self.rename.as_ref().is_some_and(|r| r.recording == id) {
            self.rename = None;
        }
        if self.redo_transcription.as_ref().is_some_and(|r| r.recording == id) {
            self.redo_transcription = None;
        }
        self.short_recordings.retain(|r| *r != id);
        self.process_imported.retain(|r| *r != id);
        self.moved_trim_ends.remove(&id);
    }
    /// Watches the chosen recordings folder, once the UI is ready to be woken.
    fn watch_folder(&mut self) {
        self.watch = None;
        let (Some(dir), Some(waker)) = (&self.folder, &self.waker) else { return };
        match watch::FolderWatch::new(dir, waker.clone()) {
            Ok(w) => self.watch = Some(w),
            Err(e) => eprintln!("greffier: cannot watch the recordings folder ({e})"),
        }
    }
    pub fn add_marker(&mut self) {
        if self.recorded() {
            self.command(Command::AddMarker);
        }
    }
    /// Screen, Mac audio, microphone.
    pub fn source(&self, i: usize) -> bool {
        let s = &self.core.settings().sources;
        [s.screen, s.mac_audio, s.micro][i]
    }
    pub fn toggle_source(&mut self, i: usize) {
        let mut r = self.core.settings().clone();
        let s = &mut r.sources;
        let v = [&mut s.screen, &mut s.mac_audio, &mut s.micro];
        *v[i] = !*v[i];
        self.command(Command::ChangeSettings(r));
        self.record_error = None;
        self.save_settings();
    }
    pub fn toggle_auto_process(&mut self) {
        let mut r = self.core.settings().clone();
        r.process_on_stop = !r.process_on_stop;
        self.command(Command::ChangeSettings(r));
        self.save_settings();
    }
    /// The macOS folder picker, to open a context folder to the agent.
    pub fn pick_context_folder(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions { title: "Dossier de contexte de l'agent".into(), directory: self.folder.clone(), ..Default::default() };
        tx.open_folder(options, |s: &mut App, answer, _| {
            if let Ok(Some(dir)) = answer {
                let mut r = s.core.settings().clone();
                if !r.context_folders.contains(&dir) {
                    r.context_folders.push(dir);
                    s.command(Command::ChangeSettings(r));
                    s.save_settings();
                }
            }
        });
    }
    pub fn remove_context_folder(&mut self, i: usize) {
        let mut r = self.core.settings().clone();
        if i < r.context_folders.len() {
            r.context_folders.remove(i);
            self.command(Command::ChangeSettings(r));
            self.save_settings();
        }
    }
    pub fn toggle_fullscreen(&mut self, tx: &mut Tx) {
        self.fullscreen = !self.fullscreen && self.recording().is_some_and(recording::playable);
        tx.toggle_full_screen();
    }
    /// Shows a tab of the recording's page. Focus leaves the control that had it (a field of the
    /// tab that goes away, the tab strip): the page's keys, Space and those of the tab, act at once.
    pub fn show_tab(&mut self, tab: Tab, tx: &mut Tx) {
        self.tab = tab;
        tx.blur();
    }
    /// Opens a recording from the sidebar. A click leaves nothing focused, so Space plays at once.
    /// The arrow keys keep focus on the list, to go on through it; Space or Return on the open
    /// recording's row then play or pause, as Space does on the page.
    pub fn open_from_sidebar(&mut self, id: RecordingId, tx: &mut Tx) {
        if !tx.by_keys() {
            self.open(id);
        } else if self.page == Page::Recording(id) {
            self.toggle_play();
        } else {
            self.open(id);
        }
    }
    pub fn open_search(&mut self) {
        let mut edit = TextEdit::new("");
        edit.focused = true;
        self.search = Some(edit);
        self.menu = None;
    }
}

/// The prototype's recordings folder: a temporary directory of this process, empty.
fn prototype_folder() -> std::path::PathBuf {
    process_temp("greffier-prototype")
}

/// An empty temporary folder of this process, `<tmp>/<name>-<pid>`: headless runs of several
/// agents at once each get their own (docs/agents/isolation.md). Those left by launches more than a
/// day old are removed.
fn process_temp(name: &str) -> std::path::PathBuf {
    let tmp = std::env::temp_dir();
    let prefix = format!("{name}-");
    for e in std::fs::read_dir(&tmp).into_iter().flatten().flatten() {
        let file = e.file_name();
        let stale = e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|d| d.as_secs() > 86_400));
        if file.to_string_lossy().strip_prefix(&prefix).is_some_and(|pid| !pid.is_empty() && pid.chars().all(|c| c.is_ascii_digit())) && stale {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
    let dir = tmp.join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// The prototype's core: fake data, temporary folder.
fn prototype() -> Greffier {
    Greffier::with_recordings(prototype_folder(), demo::adapters(), demo::recordings())
}

/// The window's core on a recordings folder, with the real resources, whose checks it starts right
/// away, and the lexicon and search cache from the app folder.
fn real_core(folder: &Path, recordings: bool) -> Greffier {
    let mut core = if recordings { Greffier::launch(folder, settings::adapters()) } else { Greffier::with_recordings(folder, settings::adapters(), vec![]) };
    let lexicon = settings::lexicon_path();
    let search_cache = Some(settings::search_cache());
    for c in [Command::ChangeSettings(greffier_core::Settings { lexicon, search_cache, ..core.settings().clone() }), Command::CheckResources] {
        if let Err(e) = core.execute(c) {
            eprintln!("greffier: {e}");
        }
    }
    core
}

/// The first-launch resources screen, as long as transcription cannot run.
fn resources_missing(core: &Greffier) -> bool {
    core.resources().iter().any(|r| r.stages.contains(&Stage::Transcription) && r.state != ResourceState::Ready)
}

fn init() -> App {
    // Headless (scenes, snapshots), the app starts from the fake data: deterministic rendering,
    // and never a write to the real recordings folder or to the app folder.
    let live = !rune::is_headless();
    if live {
        // Run from the repository's `target/`: the worktree's sandbox, never the user's data.
        match greffier_core::settings::prepare_sandbox() {
            Ok(Some(sandbox)) => eprintln!("greffier: sandbox {} (GREFFIER_REAL_HOME=1 for your real data)", sandbox.display()),
            Ok(None) => {}
            Err(e) => eprintln!("greffier: sandbox: {e}"),
        }
    }
    let folder = if live { settings::recordings_folder() } else { None };
    let (mut core, page) = match &folder {
        _ if !live => (prototype(), Page::Overview),
        Some(dir) => {
            let core = real_core(dir, true);
            let page = if resources_missing(&core) { Page::Installation } else { Page::Overview };
            (core, page)
        }
        None => (real_core(&settings::suggested_folder(), false), Page::Welcome),
    };
    // Headless, the default settings: deterministic rendering.
    let remembered = if live { settings::remembered() } else { greffier_core::settings::PersistedSettings::default() };
    // The lexicon and the cache come from the app folder (`real_core`), not from the remembered settings.
    let settings = remembered.apply(core.settings().clone());
    let _ = core.execute(Command::ChangeSettings(settings));
    let people = settings::people(&core);
    let mut app = App::new(core, page, folder, &remembered.shortcut, people, live);
    app.folds = sidebar::Folds::from_remembered(remembered.sidebar_folds.clone());
    app
}

impl App {
    /// The app on `core`, not live (no notification, keep-awake, Finder or remembered settings),
    /// on the overview: what the tests drive. The core is usually built on the fake adapters.
    pub fn with_core(core: Greffier) -> App {
        let people = core.people();
        App::new(core, Page::Overview, None, "", people, false)
    }

    fn new(core: Greffier, page: Page, folder: Option<PathBuf>, shortcut: &str, people: Vec<String>, live: bool) -> App {
        let lexicon = core.lexicon();
        App {
            core,
            sidebar: PaneState::new(272.0).range(200.0, 420.0),
            page,
            tab: Tab::Summary,
            pos: 0.0,
            playing: false,
            speed: 0,
            follow: true,
            current: None,
            followed: None,
            timeline: Viewport::FULL,
            timeline_drawn: Viewport::FULL,
            scrubbing: false,
            timeline_swipe: viewport::Swipe::default(),
            transcript_frames: 0,
            rec_phase: 0.0,
            preview: preview::Preview::default(),
            picking: None,
            toast: None,
            clock: 0.0,
            last: None,
            folds: sidebar::Folds::default(),
            shown: Default::default(),
            search: None,
            menu: None,
            confirm_delete: None,
            fullscreen: false,
            video: None,
            waker: None,
            needs_folder: page == Page::Welcome,
            folder,
            folder_error: None,
            handle: None,
            shortcut: ShortcutRecorderState::new(shortcut.parse().ok()),
            record_shortcut: RecordShortcut::default(),
            shortcuts: None,
            marker_id: None,
            record_error: None,
            short_recordings: Vec::new(),
            lexicon,
            people,
            watch: None,
            import: None,
            process_imported: Vec::new(),
            moved_trim_ends: Default::default(),
            trim_grab: None,
            menu_bar: None,
            app_menu: None,
            rename: None,
            redo_transcription: None,
            redo_menu: false,
            awake: None,
            doubt: 0,
            correction: None,
            listen_until: None,
            permissions_shown: None,
            live,
            notifications: live.then(|| Box::new(MacNotifications) as Box<dyn NotificationPermission>),
            background: false,
            idle: IdlePolicy::new(false, IDLE_QUIT, 0.0),
            listener: None,
            login_item: (live && settings::installed_app()).then(|| Box::new(login::MacLoginItem) as Box<dyn LoginItem>),
            login_shown: None,
            login_read_at: f64::NEG_INFINITY,
            login_error: None,
            capturing_now: Arc::default(),
        }
    }
}

fn setup(s: &mut App, waker: Waker) {
    if let Some((_, p)) = &s.video {
        p.set_waker(waker.clone());
    }
    s.waker = Some(waker);
    s.watch_folder();
}

/// The app registers the capture shortcut system-wide; it starts or stops the capture.
impl Registrar for AppHandle<App> {
    type Id = Registration;
    fn register(&self, shortcut: &Shortcut) -> Result<Registration, ShortcutError> {
        let id = self.register_shortcut(shortcut.clone(), |s: &mut App, _| s.toggle_capture())?;
        Ok(Box::new(id))
    }
    fn unregister(&self, id: Registration) {
        if let Ok(id) = id.downcast::<ShortcutId>() {
            let _ = self.unregister_shortcut(*id);
        }
    }
}

/// Advances playback and moves the core's time forward (capture, processing queue).
fn poll(s: &mut App, clock: f64, tx: &mut Tx) -> bool {
    let dt = s.last.map_or(0.0, |l| (clock - l).clamp(0.0, 0.25));
    s.clock = clock;
    let mut active = false;
    let mut changed = false;
    let pos_before = s.pos;
    // The frame that moved the timeline's view has been drawn: what changes on the timeline from
    // now on moves on its springs again, until the view moves next. No commit is needed for that.
    s.timeline_drawn = s.timeline;

    // The shortcut field left the screen while capturing (a capture started from the menu bar
    // opens its page): the capture ends there, and the global shortcut comes back.
    if s.page != Page::Settings && s.shortcut.is_recording() {
        s.shortcut.cancel();
        s.follow_shortcut_capture();
        changed = true;
    }
    // The video only plays on its recording's page.
    if s.video.is_some() && s.player().is_none() {
        s.close_video();
        s.playing = false;
    }
    if let Some(p) = s.player() {
        // The real video gives the position; read it again while it plays.
        let (pos, playing) = (p.time(), p.is_playing());
        if playing || s.playing != playing || (pos - s.pos).abs() > 0.01 {
            changed = true;
        }
        s.playing = playing;
        s.pos = pos;
        if playing {
            active = true;
        }
        s.current = s.recording().and_then(|m| m.utterance_at(s.pos));
    } else if s.playing {
        active = true;
        changed = true;
        let speed = SPEEDS[s.speed];
        let dur = s.duration();
        s.pos = (s.pos + dt * speed).min(dur);
        if s.pos >= dur {
            s.playing = false;
        }
        s.current = s.recording().and_then(|m| m.utterance_at(s.pos));
    }
    // The timeline pages along with playback when the playhead leaves its view (it lands at
    // once, as any move of the view does: `timeline::view`).
    if s.playing && s.follow_on_timeline(pos_before) {
        changed = true;
    }
    // « Écouter » on a passage to check stops at the end of its excerpt.
    if s.listen_until.is_some_and(|t| s.playing && s.pos >= t) {
        s.pause();
        changed = true;
    }
    // A correction no longer shown (other tab, other page) is abandoned.
    if s.correction.is_some() && !check::correction_shown(s) {
        s.correction = None;
        changed = true;
    }
    // The transcript follows the current utterance (playback, seek, tab change).
    if s.tab != Tab::Transcript {
        s.followed = None;
        s.transcript_frames = 0;
    } else if s.follow && (s.current != s.followed || s.transcript_frames < 3) {
        if let Some(i) = s.current {
            tx.scroll_center_in("transcript-scroll", format!("u{i}"));
        }
        s.followed = s.current;
        s.transcript_frames += 1;
        active = true;
    }

    if s.recorded() {
        s.rec_phase += dt;
    }
    // The permissions card follows macOS: the answer to its prompt (« Allow », « Don't Allow »)
    // or a change in System Settings shows within a second, without a click.
    if matches!(s.page, Page::Capture | Page::Settings) {
        let notifications = s.notifications.as_ref().and_then(|n| n.state());
        let now = (s.core.permissions(), notifications);
        if s.permissions_shown != Some(now) {
            s.permissions_shown = Some(now);
            changed = true;
        }
        let all_granted = greffier_core::adapters::Permission::ALL.into_iter().all(|p| now.0.state(p) == PermissionState::Granted)
            && notifications.is_none_or(|n| n == PermissionState::Granted);
        if !all_granted && !active {
            tx.wake_after(Duration::from_millis(500));
        }
    } else {
        s.permissions_shown = None;
    }
    // The login switch follows macOS too: turned on again in System Settings, it shows within a
    // second. Read once a second at most (an XPC call), not on each frame of an animation.
    if s.page == Page::Settings
        && let Some(item) = &s.login_item
    {
        if s.login_shown.is_none() || s.clock - s.login_read_at >= 1.0 {
            let now = item.status();
            s.login_read_at = s.clock;
            if s.login_shown != Some(now) {
                s.login_shown = Some(now);
                changed = true;
            }
        }
        if s.login_shown == Some(login::Status::NeedsApproval) && !active {
            tx.wake_after(Duration::from_secs(1));
        }
    } else {
        // Read again as soon as the settings show again.
        s.login_shown = None;
    }
    // A file changed in the recordings folder: the core rereads what changed outside the app.
    if s.watch.as_ref().is_some_and(watch::FolderWatch::has_changed) {
        let events = s.core.rescan_folder();
        changed |= !events.is_empty();
        s.handle(events);
    }
    let events = s.core.advance(dt);
    if s.core.busy() || !events.is_empty() {
        active = true;
        changed = true;
    }
    s.handle(events);
    s.follow_core();
    // The preview follows the recorded screen while its page is on screen, and only then.
    if s.preview_shown() {
        changed |= s.preview.refresh(&mut s.core, clock);
    } else if !s.recorded() {
        s.preview.clear();
    }

    if let Some(t) = &s.toast {
        if clock > t.until {
            s.toast = None;
            changed = true;
        } else {
            active = true;
        }
    }

    s.quit_when_idle(clock, active, tx);

    if active {
        s.last = Some(clock);
        tx.wake_after(Duration::from_millis(80));
    } else {
        s.last = None;
    }
    changed
}

fn on_key(s: &mut App, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if s.fullscreen && ev.key == Key::Escape {
        s.toggle_fullscreen(tx);
        return true;
    }
    if shell::is_sidebar_toggle(ev) {
        s.sidebar.toggle();
        return true;
    }
    if ev.is_command('k') {
        if s.search.is_some() { s.search = None } else { s.open_search() }
        return true;
    }
    // The correction, inline in the page, keeps the ⌘ shortcuts from it too (⌘1 to ⌘5 would
    // abandon it).
    if s.window_open() || s.correction.is_some() || s.shortcut.is_recording() {
        return false;
    }
    // The global shortcut takes ⇧⌘R when registered; otherwise (headless, refused), the app keeps it.
    if ev.is_command('r') && ev.mods.shift && !s.record_shortcut.is_registered() {
        s.toggle_capture();
        return true;
    }
    // ⌘⌫: delete the open recording (after confirmation).
    if ev.mods.cmd && ev.key == Key::Backspace && let Page::Recording(id) = s.page {
        s.confirm_delete = Some(id);
        return true;
    }
    if ev.is_command('m') && s.recorded() {
        s.add_marker();
        return true;
    }
    for (i, c) in ['1', '2', '3', '4', '5'].into_iter().enumerate() {
        if ev.is_command(c) && s.recording().is_some() {
            s.show_tab(TABS[i], tx);
            return true;
        }
    }
    // ⌘0: the timeline shows the whole recording again. The physical key too, for a layout (French
    // AZERTY) where 0 is shifted. Plain ⌘ only: not with ⌥, ⇧ (⇧⌘0 on AZERTY types 0) or ⌃,
    // which on macOS comes with ⌘ (elsewhere, Ctrl is the ⌘ key).
    let plain = ev.mods.cmd && !ev.mods.alt && !ev.mods.shift && !(ev.mods.ctrl && ev.mods.logo);
    if plain && (ev.is_command('0') || tx.physical_key() == Some(rune::PhysicalKeyCode::Digit0)) && s.recording().is_some() {
        s.reset_timeline();
        tx.instant();
        return true;
    }
    if s.recording().is_none() || ev.mods.cmd || s.text_field_open() {
        return false;
    }
    if s.tab == Tab::Doubts && check::on_key(s, ev, tx) {
        return true;
    }
    if s.tab == Tab::Transcript
        && matches!(&ev.key, Key::Text(t) if t.eq_ignore_ascii_case("c"))
        && let Some(i) = s.current
    {
        s.start_correction(check::Target::Utterance(i));
        return true;
    }
    match &ev.key {
        Key::Text(t) if t == " " => s.toggle_play(),
        Key::Left => s.seek(s.pos - 10.0),
        Key::Right => s.seek(s.pos + 10.0),
        Key::Text(t) if t == "f" => s.toggle_fullscreen(tx),
        _ => return false,
    }
    true
}

fn view(s: &App, cx: &mut Cx<App>) -> El {
    let k = Kit::neutral(cx.system_dark());
    let mut layer = Vec::new();
    let main = match s.page {
        _ if s.needs_folder => pages::welcome(s, &k),
        Page::Welcome => pages::welcome(s, &k),
        Page::Overview => pages::overview(s, &k),
        Page::Capture => pages::capture(s, &k),
        Page::Settings => pages::settings(s, &k),
        Page::Installation => pages::installation(s, &k),
        Page::Recording(_) => match s.recording() {
            Some(m) => recording::page(s, m, &k, cx, &mut layer),
            None => pages::overview(s, &k),
        },
    };
    let main = pages::with_toast(s, &k, main);
    // SplitView's toolbar strip is empty: the content moves up over it while the sidebar is
    // open. Closed, the strip keeps room for the traffic lights and the sidebar button.
    let main = if s.sidebar.is_open() { main.mt(-shell::TOOLBAR_HEIGHT) } else { main };
    let shell = SplitView::new(main)
        .sidebar(&s.sidebar, |s: &mut App| &mut s.sidebar, sidebar::view(s, &k, &mut layer))
        .titlebar_inset(cx.titlebar_inset())
        .frame_inset(8.0)
        .toolbar_in_panel()
        .sidebar_padding(18.0, 10.0)
        .sidebar_toggle(SidebarToggle::new().size(ControlSize::Large).past_lights(16.0).edge(18.0).gap(4.0).in_header())
        .pane_motion(PaneMotion::new().spring(Spring::new(0.3, 0.0)))
        .reduced_motion(cx.is_reduced_motion())
        .build(&k);
    recording::fullscreen(s, &k, cx, &mut layer);
    overlays::search(s, &k, &mut layer);
    overlays::confirm_delete(s, &k, &mut layer);
    overlays::short_recording(s, &k, &mut layer);
    title::window(s, &k, &mut layer);
    redo::window(s, &k, &mut layer);
    import::window(s, &k, &mut layer);
    import::process_window(s, &k, &mut layer);
    // Files dropped anywhere on the window open the import.
    rune_kit::root(shell, layer).on_drop_files(|s: &mut App, files, _| s.propose_import(files))
}

fn scene_meeting(s: &mut App) {
    s.open(2);
    s.seek(greffier_core::hms(0, 44, 5));
}
fn scene_transcript(s: &mut App) {
    scene_meeting(s);
    s.tab = Tab::Transcript;
}
fn scene_doubts(s: &mut App) {
    scene_meeting(s);
    s.tab = Tab::Doubts;
}
/// One passage settled (hypothesis accepted), and the next one being corrected.
fn scene_doubt_fix(s: &mut App) {
    scene_doubts(s);
    s.resolve_doubt(0, greffier_core::Resolution::AcceptHypothesis);
    if let Some(i) = s.recording().and_then(|m| check::selected(s, m)) {
        s.start_correction(check::Target::Passage(i));
    }
}
/// Correcting an utterance in the Transcript tab.
fn scene_transcript_fix(s: &mut App) {
    scene_transcript(s);
    if let Some(i) = s.current {
        s.start_correction(check::Target::Utterance(i));
    }
}
fn scene_people(s: &mut App) {
    scene_meeting(s);
    s.tab = Tab::Speakers;
}
/// Speakers: correcting SPEAKER_01's name, open.
fn scene_people_naming(s: &mut App) {
    scene_people(s);
    s.start_naming(1);
}
/// Speakers: SPEAKER_02 merged into Jérôme, merging Pablo open.
fn scene_people_merged(s: &mut App) {
    scene_people(s);
    s.command(Command::MergeSpeakers { recording: 2, speaker: 2, into: 0 });
    s.start_merging(4);
}
fn scene_info(s: &mut App) {
    scene_meeting(s);
    s.tab = Tab::Info;
}
/// 12 min 34 of capture (time sped up ×20), a marker at 5 min 12, the preview showing the
/// recorded screen.
fn scene_capture(s: &mut App) {
    s.start_capture();
    s.core.advance(312.0 / demo::CAPTURE_SPEED);
    s.add_marker();
    s.core.advance(442.0 / demo::CAPTURE_SPEED);
    s.rec_phase = 1.3;
    s.preview.refresh(&mut s.core, 0.0);
}
/// The capture page before starting: sources and permissions.
fn scene_record_ready(s: &mut App) {
    s.page = Page::Capture;
}
/// When a 12 s capture stops (real-time capture): offered for deletion.
fn scene_short_recording(s: &mut App) {
    let adapters = greffier_core::adapters::Adapters { capture: Box::new(greffier_core::fake::FakeCapture::new(1.0, 0.0)), ..demo::adapters() };
    s.core = Greffier::with_recordings(prototype_folder(), adapters, demo::recordings());
    s.start_capture();
    s.core.advance(12.0);
    s.stop_capture();
}
/// Two short recordings stopped one after the other, the first one kept: the question is now about
/// the second (8 s).
fn scene_short_recordings(s: &mut App) {
    scene_short_recording(s);
    s.start_capture();
    s.core.advance(8.0);
    s.stop_capture();
    s.keep_short_recording();
}
/// The recording to process, transcribed, 40 % into the review.
fn scene_processing(s: &mut App) {
    s.open(1);
    s.process(1);
    s.core.advance(0.0);
    s.core.advance(demo::simulated_duration(Stage::Transcription));
    s.core.advance(0.4 * demo::simulated_duration(Stage::Review));
}
/// The queue: today's recording in transcription, the release review waiting behind it.
fn scene_queue(s: &mut App) {
    let second = s.core.recordings()[1].id;
    s.process(1);
    s.core.advance(0.0);
    s.core.advance(0.5 * demo::simulated_duration(Stage::Transcription));
    s.command(Command::Redo { recording: second, stage: Stage::Summary });
    s.open(second);
}
/// Transcription failed: the message and « Réessayer cette étape ».
fn scene_failed(s: &mut App) {
    let transcriber = greffier_core::fake::FakeTranscriber::new(1.0, |_| Err("Le média n'a pas de son.".into()));
    let adapters = greffier_core::adapters::Adapters { transcriber: Box::new(transcriber), ..demo::adapters() };
    s.core = Greffier::with_recordings(prototype_folder(), adapters, demo::recordings());
    s.open(1);
    s.process(1);
    s.core.advance(0.0);
    s.core.advance(1.0);
}
/// The Transcript tab's « Refaire… » menu.
fn scene_redo(s: &mut App) {
    scene_transcript(s);
    s.redo_menu = true;
}
/// « Refaire la transcription… »: the speaker count before running it again.
fn scene_redo_transcription(s: &mut App) {
    scene_transcript(s);
    s.start_redo_transcription(2);
    if let Some(r) = &mut s.redo_transcription {
        r.number = Some(4);
    }
}
/// A capture left running: 40 min, the call ended at 28 min; the proposed end on the timeline.
fn scene_trim(s: &mut App) {
    s.start_capture();
    s.core.advance(2400.0 / demo::CAPTURE_SPEED);
    s.stop_capture();
    s.core.advance(2.0);
    s.seek(greffier_core::hms(0, 27, 40));
}
/// The proposed end moved to 30 min with the timeline's handle.
fn scene_trim_moved(s: &mut App) {
    scene_trim(s);
    if let Page::Recording(id) = s.page {
        s.move_trim_end(id, 1800.0);
    }
}
/// The proposed end on a timeline zoomed in around it (⌘ + wheel), the playhead before it.
fn scene_trim_zoomed(s: &mut App) {
    scene_trim(s);
    if let Page::Recording(id) = s.page
        && let Some(end) = s.trim_end(id)
    {
        let len = s.timeline_length();
        let w = 560.0;
        s.zoom_timeline(8.0, s.timeline.x(end, len, w), w);
    }
}
/// « Recadrer… » on a recording whose call goes on to the end: no end found, placed by hand at
/// 1:02:13 of a 1 h 30 media.
fn scene_trim_by_hand(s: &mut App) {
    let audio = greffier_core::fake::FakeAudioLevels::new(1.5, |r| Ok(Some(demo::mac_audio_levels(r.duration, r.duration))));
    let adapters = greffier_core::adapters::Adapters { audio_levels: Box::new(audio), ..demo::adapters() };
    s.core = Greffier::with_recordings(prototype_folder(), adapters, demo::recordings());
    let mut settings = s.core.settings().clone();
    settings.process_on_stop = false;
    s.command(Command::ChangeSettings(settings));
    s.start_capture();
    s.core.advance(5400.0 / demo::CAPTURE_SPEED);
    s.stop_capture();
    s.core.advance(2.0);
    if let Page::Recording(id) = s.page {
        s.find_trim_end(id);
        s.core.advance(2.0);
        s.move_trim_end(id, greffier_core::hms(1, 2, 13));
    }
}
fn scene_unprocessed(s: &mut App) {
    s.open(1);
}
fn scene_settings(s: &mut App) {
    s.page = Page::Settings;
}
/// The « Changer le titre » window on the open recording.
fn scene_rename(s: &mut App) {
    scene_meeting(s);
    s.start_rename(2);
}
/// The settings with two context folders open to the agent.
fn scene_context(s: &mut App) {
    let folders = ["/Users/odile/Documents/Notes", "/Users/odile/Projets/Atelier"].map(PathBuf::from).to_vec();
    s.command(Command::ChangeSettings(greffier_core::Settings { context_folders: folders, ..s.core.settings().clone() }));
    s.page = Page::Settings;
}
/// First launch: a download, an installation, a wrong sha256, `claude` missing.
fn scene_installation(s: &mut App) {
    let adapters = greffier_core::adapters::Adapters { resources: Box::new(FakeResources::fixed(demo::installing_resources())), ..demo::adapters() };
    s.core = Greffier::with_recordings(prototype_folder(), adapters, demo::recordings());
    s.page = Page::Installation;
}
/// The bounded sidebar on two years of recordings: pinned, to review, the window, « Plus tôt »
/// collapsed (issue #84).
fn scene_sidebar(s: &mut App) {
    let mut recordings = demo::recordings();
    // The workshop of this week is pinned too.
    if let Some(m) = recordings.iter_mut().find(|m| m.title.starts_with("Atelier")) {
        m.pinned = true;
    }
    recordings.extend(demo::history());
    s.core = Greffier::with_recordings(prototype_folder(), demo::adapters(), recordings);
}
/// [`scene_sidebar`] with « À revoir » and the window collapsed: their most urgent status in
/// place of their count, the open recording still under « Semaine dernière »; « Plus tôt » expanded
/// on its months, then « Mois précédents… ».
fn scene_sidebar_collapsed(s: &mut App) {
    scene_sidebar(s);
    let open = s.core.recordings().iter().find(|m| m.title.starts_with("Daily : bandeau KPI") && m.start.month == 11 && m.start.year == 2026).map(|m| m.id);
    if let Some(id) = open {
        s.open(id);
    }
    for fold in ["to-review", "this-week", "last-week", "earlier", "2026-10"] {
        s.toggle_fold(fold);
    }
}
fn scene_search(s: &mut App) {
    s.open_search();
    if let Some(e) = &mut s.search {
        *e = TextEdit::new("bookmarks");
        e.focused = true;
    }
}
fn scene_menu(s: &mut App) {
    s.menu = Some((2, PointerPress { x: 180.0, y: 520.0 }));
}
fn scene_fullscreen(s: &mut App) {
    scene_meeting(s);
    s.fullscreen = true;
}
fn scene_delete(s: &mut App) {
    s.confirm_delete = Some(2);
}
fn scene_welcome(s: &mut App) {
    s.core = Greffier::with_recordings(prototype_folder(), demo::adapters(), vec![]);
    s.page = Page::Welcome;
    s.needs_folder = true;
}
/// The core tests' sample recordings (a copy), the complete recording open at 0:00:05.
fn scene_folder(s: &mut App) {
    let dir = prototype_folder();
    copy_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures/recordings-folder"), &dir);
    s.core = Greffier::open(&dir, demo::adapters());
    s.folder = Some(dir);
    if let Some(id) = s.core.recordings().first().map(|m| m.id) {
        s.open_at(id, 5.0);
    }
}
fn copy_dir(from: &Path, to: &Path) {
    let _ = std::fs::create_dir_all(to);
    for e in std::fs::read_dir(from).into_iter().flatten().flatten() {
        let target = to.join(e.file_name());
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            copy_dir(&e.path(), &target);
        } else {
            let _ = std::fs::copy(e.path(), target);
        }
    }
}
/// The sample recordings: the one that only has its media.
fn scene_video_only(s: &mut App) {
    scene_folder(s);
    if let Some(id) = s.core.recordings().get(1).map(|m| m.id) {
        s.open(id);
    }
}

/// The import window on a sample recording's video and transcription.
fn scene_import(s: &mut App) {
    scene_folder(s);
    s.page = Page::Overview;
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures/recordings-folder/2026-11-18 09h15 - Réunion");
    let dir = process_temp("greffier-prototype-import");
    let _ = std::fs::create_dir_all(&dir);
    let media = dir.join("Point banc de test.mp4");
    let transcription = dir.join("Point banc de test.json");
    let _ = std::fs::copy(fixture.join("2026-11-18 09h15 - Réunion - média.mp4"), &media);
    let _ = std::fs::copy(fixture.join("2026-11-18 09h15 - Réunion - transcription.json"), &transcription);
    s.propose_import(&[media, transcription]);
    // The copied file's date changes at each render: pin it.
    if let Some(d) = &mut s.import {
        d.date = TextEdit::new("2026-11-18");
        d.hour = TextEdit::new("09:15");
    }
}
/// After the import: the now-or-later question.
fn scene_imported(s: &mut App) {
    scene_import(s);
    s.confirm_import();
}

/// The app's specification: its state, view, keys, polling and scenes. [`app`] adds the window's
/// chrome and menu; the tests build a headless runtime from it with their own state.
pub fn spec() -> AppSpec<App> {
    AppSpec {
        on_key: Some(on_key),
        poll: Some(poll),
        setup: Some(setup),
        min_size: Some((980.0, 640.0)),
        scenes: &[
            ("meeting", scene_meeting),
            ("transcript", scene_transcript),
            ("doubts", scene_doubts),
            ("doubt-fix", scene_doubt_fix),
            ("transcript-fix", scene_transcript_fix),
            ("people", scene_people),
            ("people-naming", scene_people_naming),
            ("people-merged", scene_people_merged),
            ("info", scene_info),
            ("recording", scene_capture),
            ("record-ready", scene_record_ready),
            ("short-recording", scene_short_recording),
            ("short-recordings", scene_short_recordings),
            ("processing", scene_processing),
            ("queue", scene_queue),
            ("failed", scene_failed),
            ("unprocessed", scene_unprocessed),
            ("trim", scene_trim),
            ("trim-moved", scene_trim_moved),
            ("trim-zoomed", scene_trim_zoomed),
            ("trim-by-hand", scene_trim_by_hand),
            ("redo", scene_redo),
            ("redo-transcription", scene_redo_transcription),
            ("settings", scene_settings),
            ("context", scene_context),
            ("rename", scene_rename),
            ("installation", scene_installation),
            ("sidebar", scene_sidebar),
            ("sidebar-collapsed", scene_sidebar_collapsed),
            ("search", scene_search),
            ("menu", scene_menu),
            ("delete", scene_delete),
            ("fullscreen", scene_fullscreen),
            ("welcome", scene_welcome),
            ("folder", scene_folder),
            ("video-only", scene_video_only),
            ("import", scene_import),
            ("imported", scene_imported),
        ],
        ..AppSpec::new("Greffier", (1360.0, 860.0), init, view)
    }
}

/// Rune's own words in French: the menu bar's Édition and Fenêtre menus and their items (and the
/// same Cut, Copy, Paste and Select All in a text field's menu). `None` keeps Rune's English.
pub fn rune_label(label: rune::Label<'_>) -> Option<String> {
    use rune::Label;
    let text = match label {
        Label::Menu("Edit") => "Édition",
        Label::Menu("Window") => "Fenêtre",
        Label::Undo => "Annuler",
        Label::Redo => "Rétablir",
        Label::Cut => "Couper",
        Label::Copy => "Copier",
        Label::Paste => "Coller",
        Label::SelectAll => "Tout sélectionner",
        Label::Minimize => "Placer dans le Dock",
        Label::Close => "Fermer",
        _ => return None,
    };
    Some(text.into())
}

/// The app with its window's chrome, its menus (« Greffier », « Fichier », « Présentation »,
/// Rune's « Édition » and « Fenêtre » in French) and its global shortcuts; in the window, also its
/// menu bar icon, the click on « Bilan prêt » and, if `launch` serves, the command line's socket.
/// Started in the background, it has no window nor Dock icon until it is opened (the menu bar's
/// « Ouvrir », the Finder or the Dock, a second launch), and quits on its own once idle.
pub fn app(launch: Launch) -> rune::App<App> {
    // Before the window starts: Rune titles its menus then.
    rune::set_labels(rune_label);
    let chrome = Chrome { full_size_content: true, traffic_lights: Some((16.0, 25.0)), drag_regions: true };
    let spec = spec();
    let import = rune::MenuItem::new("Importer…", |s: &mut App, tx: &mut rune::Tx| s.pick_import(tx)).id("import").menu("Fichier").key_equivalent("cmd+i".parse().expect("shortcut"));
    // `--background` is ours: Rune gets the other arguments.
    let rune_args = std::env::args().skip(1).filter(|a| a != "--background");
    let idle_quit = idle_quit_delay();
    // The timeline's whole recording again, where ⌘0 shows. `on_key` sees ⌘0 first (on any
    // keyboard layout): on a recording page it takes it and the item stays out of it, so it runs
    // once; elsewhere the item runs, and there is no timeline to change.
    let whole = rune::MenuItem::new("Afficher tout l'enregistrement", |s: &mut App, tx: &mut rune::Tx| {
        s.reset_timeline();
        tx.instant();
    })
    .id("whole-recording")
    .menu("Présentation")
    .key_equivalent("cmd+0".parse().expect("shortcut"))
    .keys_first();
    // Greffier keeps running in the menu bar (icon, global shortcut) without its window: ⌘Q or
    // « Quitter Greffier » quits it. The window opens at launch unless macOS launched Greffier
    // at login or the command line in the background (decided in the first update), and closing
    // it takes the Dock icon away (`App::present`).
    let mut app = rune::App::new(spec)
        .init(move || if launch.background { init().in_background(idle_quit) } else { init() })
        .args(rune_args)
        .chrome(chrome)
        .menu_item(import)
        .menu_item(whole)
        .windowless()
        .on_close(|s: &mut App, _| {
            s.present(presence::Event::WindowClosed);
        })
        .on_reopen(command_line::on_reopen)
        .on_quit(|s: &mut App, _| s.quitting());
    if launch.background {
        // No Dock icon nor activation until the window shows (`App::window_shown`); the Edit
        // and Window menus, which a regular app gets by itself, then come with the app menu.
        app = app.accessory().standard_menus();
    }
    let handle = app.handle();
    let shared = handle.clone();
    let shared_for_clicks = handle.clone();
    handle.update(move |s, tx| {
        s.shortcuts = Some(Box::new(shared.clone()));
        s.handle = Some(shared);
        // The first update runs while AppKit finishes launching, with the launch's Apple event.
        let how = if launch.background { presence::Launch::InBackground } else { presence::launch() };
        s.present(presence::Event::Launched(how));
        s.register_record_shortcut();
        if s.live {
            s.install_menu_bar();
            // ⌘Q, the Dock's Quit and quit Apple events: never during a capture, unless the
            // session ends (`presence::quit_allowed`).
            let (capturing, h) = (s.capturing_now.clone(), shared_for_clicks.clone());
            presence::guard_quit(move |asked| {
                let refused = !presence::quit_allowed(asked, capturing.load(Ordering::Acquire));
                if refused {
                    h.update(|s: &mut App, _| s.quit_refused());
                }
                refused
            });
            // Once winit's and Rune's menus are in place (the first update runs after the
            // window started).
            s.install_app_menu();
            // A click on « Bilan prêt » opens the recording, even if the window was closed.
            // `show_window` (`h.open()`) shows the window, restores it only if minimized and
            // activates the app. Not `rune_notify::bring_to_front()`: it deminiaturizes a window
            // that is not minimized, and AppKit then throws an exception that aborts the app
            // (macOS 27).
            let h = shared_for_clicks.clone();
            rune_notify::on_click(move |click| {
                let Some(name) = click.get("folder").map(str::to_owned) else { return };
                h.update(move |s: &mut App, _| {
                    s.show_window();
                    s.open_folder_named(&name);
                });
            });
        }
        if launch.serve {
            s.listen(tx);
        }
        // Without a window nothing else wakes `poll`, which counts the idle time.
        if launch.background {
            tx.wake_after(Duration::from_millis(100));
        }
    });
    app
}

