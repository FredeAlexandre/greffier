//! Greffier lives in the menu bar: always running, with its icon there and its global shortcut.
//! It has a Dock icon (and a place in ⌘Tab) only while its window is open.
//!
//! What to do is decided here, without AppKit ([`step`]); the app carries out the [`Step`]
//! (Rune's `AppHandle::open` and [`window_wanted`]), and the macOS adapter only tells how the app
//! was launched ([`launch`]), makes the activation policy and the activation follow the window
//! ([`window_wanted`], [`dock`]), and asks before every quit ([`guard_quit`], [`quit_allowed`]).

/// How Greffier was launched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Launch {
    /// By macOS at login, as a login item (« Ouvrir Greffier au démarrage du Mac »).
    AtLogin,
    /// By the user: Finder, Spotlight, Raycast, `open`, a terminal.
    ByHand,
    /// By the command line, to answer it (`greffier --background`, ADR 0006).
    InBackground,
}

/// The Apple event AppKit is handling (the one the app was launched with, or a quit), as far as
/// [`Launch`] and [`QuitAsked`] need it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppleEvent {
    /// The event ID (`kAEOpenApplication`, `kAEQuitApplication`…).
    pub id: u32,
    /// The enum code in its `keyAEPropData` parameter, if any: why macOS launched the app.
    pub launched_as: Option<u32>,
    /// The enum code in its `keyAEQuitReason` parameter, if any: why macOS quits the app.
    pub quit_reason: Option<u32>,
}

/// `kAEOpenApplication`.
const OPEN_APPLICATION: u32 = u32::from_be_bytes(*b"oapp");
/// `keyAELaunchedAsLogInItem`.
const LAUNCHED_AS_LOGIN_ITEM: u32 = u32::from_be_bytes(*b"lgit");
/// `kAEQuitApplication`.
const QUIT_APPLICATION: u32 = u32::from_be_bytes(*b"quit");
/// The `keyAEQuitReason`s (AERegistry.h): `kAEReallyLogOut`, `kAERestart`, `kAEShutDown`, and
/// `kAEQuitAll` (the system quits every app, as for an update's restart).
const SESSION_ENDS: [u32; 4] = [
    u32::from_be_bytes(*b"rlgo"),
    u32::from_be_bytes(*b"rest"),
    u32::from_be_bytes(*b"shut"),
    u32::from_be_bytes(*b"quia"),
];

impl Launch {
    /// The launch told by the Apple event the app was launched with: macOS opens a login item
    /// with an « open application » event marked `keyAELaunchedAsLogInItem`. No event (a
    /// terminal) or any other one is a launch by hand.
    pub fn from_apple_event(event: Option<AppleEvent>) -> Launch {
        match event {
            Some(AppleEvent { id: OPEN_APPLICATION, launched_as: Some(LAUNCHED_AS_LOGIN_ITEM), .. }) => Launch::AtLogin,
            _ => Launch::ByHand,
        }
    }
}

/// What may change whether Greffier shows its window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Launched(Launch),
    /// The window closed (red button, ⌘W).
    WindowClosed,
    /// Something asks for the window: « Ouvrir Greffier » in the menu bar, a click on the
    /// « Bilan prêt » notification, a recording that could not start or was interrupted.
    OpenAsked,
    /// Greffier was opened again while it runs (Finder, Spotlight, Raycast, `open`, its Dock
    /// icon), with whether its window shows.
    Reopened { window_shown: bool },
}

/// What the app does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The Dock icon back, then the window shown and the app activated, the window in front.
    ShowWindow,
    /// No Dock icon nor place in ⌘Tab: only the menu bar icon (and the global shortcut).
    MenuBarOnly,
    Nothing,
}

/// What follows `event`.
pub fn step(event: Event) -> Step {
    match event {
        Event::Launched(Launch::ByHand) | Event::OpenAsked | Event::Reopened { window_shown: false } => Step::ShowWindow,
        Event::Launched(Launch::AtLogin | Launch::InBackground) | Event::WindowClosed => Step::MenuBarOnly,
        // macOS already activates the app, its window in front.
        Event::Reopened { window_shown: true } => Step::Nothing,
    }
}

/// How long, in seconds, the window stays closed before the Dock icon goes: a window opened
/// again at once (closed, then `open -a` straight after) keeps its icon, never flipped.
pub const CLOSED_FOR: f64 = 0.25;
/// The shortest time, in seconds, between two changes of the Dock icon: flipped faster (accessory
/// for 60 ms, then regular), the Dock is left with extra Greffier tiles.
pub const MIN_GAP: f64 = 0.3;

/// The Dock as it stands, for [`dock`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dock {
    /// The window is open (shown, or asked to show).
    pub window_open: bool,
    /// Seconds since the window opened or closed (infinite if it never showed).
    pub window_for: f64,
    /// The Dock icon shows (the regular activation policy).
    pub icon: bool,
    /// Seconds since the Dock icon last changed (infinite if it never did).
    pub since_flip: f64,
}

/// What to do with the Dock icon.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DockStep {
    /// The regular policy: the Dock icon and a place in ⌘Tab.
    ShowIcon,
    /// The accessory policy: the menu bar icon only.
    HideIcon,
    Keep,
    /// Ask again in that many seconds.
    WaitFor(f64),
}

/// The Dock icon follows the window: there while it is open, gone once it has stayed closed for
/// [`CLOSED_FOR`], never changed twice within [`MIN_GAP`].
pub fn dock(d: Dock) -> DockStep {
    let wait = match (d.window_open, d.icon) {
        (true, true) | (false, false) => return DockStep::Keep,
        (true, false) => MIN_GAP - d.since_flip,
        (false, true) => (CLOSED_FOR - d.window_for).max(MIN_GAP - d.since_flip),
    };
    match (wait > 0.0, d.window_open) {
        (true, _) => DockStep::WaitFor(wait),
        (false, true) => DockStep::ShowIcon,
        (false, false) => DockStep::HideIcon,
    }
}

/// Who asks Greffier to quit, as macOS asks the app (`applicationShouldTerminate:`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuitAsked {
    /// ⌘Q, the Dock's Quit, AppleScript `quit`, another app.
    ByUser,
    /// A logout, restart or shutdown, or the system quitting every app.
    SessionEnds,
}

impl QuitAsked {
    /// Who asks, told by the Apple event AppKit handles when it asks: a session ending sends a
    /// « quit application » event with a `keyAEQuitReason`; ⌘Q and the Dock send no event.
    pub fn from_apple_event(event: Option<AppleEvent>) -> QuitAsked {
        match event {
            Some(AppleEvent { id: QUIT_APPLICATION, quit_reason: Some(reason), .. }) if SESSION_ENDS.contains(&reason) => QuitAsked::SessionEnds,
            _ => QuitAsked::ByUser,
        }
    }
}

/// Whether Greffier quits when asked. Quitting during a recording would cut it off: the user
/// stops it first (the menu bar's « Quitter Greffier » is greyed out then too). A logout, restart
/// or shutdown is never held up: the app stops the recording as it quits.
pub fn quit_allowed(asked: QuitAsked, recording: bool) -> bool {
    !recording || asked == QuitAsked::SessionEnds
}

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::{guard_quit, launch, window_wanted};
