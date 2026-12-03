//! Greffier's icon in the menu bar, and its application menu (the menu bar's « Greffier » menu).
//! Rune doesn't provide either on macOS, so they are written in `objc2` (NSStatusItem, NSMenu),
//! from the main thread (ADR 0004).
//!
//! What they show is computed here, without AppKit ([`menu`], [`app_menu`]); the macOS adapters
//! ([`MenubarIcon`], [`AppMenu`]) only display it and return the user's [`Choice`]s and
//! [`AppChoice`]s. Neither the core nor the Rune UI sees `objc2`.
//!
//! Greffier lives in the menu bar: [`presence`] decides when it also has a window and a Dock
//! icon and whether it may quit, and [`login`] is its « Ouvrir Greffier au démarrage du Mac »
//! setting, in the same way.

pub mod login;
pub mod presence;

/// What the app tells the menu bar. `waiting` counts the meetings whose proposed end waits for
/// the user's answer in the window (Trim).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    /// No recording. `possible` is false as long as a recording can't start (meetings folder not
    /// chosen yet).
    Ready { possible: bool, waiting: usize },
    /// A recording has been running for `duration` seconds.
    Recording { duration: f64, waiting: usize },
}

impl State {
    /// The meetings whose proposed end waits for the user's answer.
    pub fn waiting(self) -> usize {
        match self {
            State::Ready { waiting, .. } | State::Recording { waiting, .. } => waiting,
        }
    }
}

/// What the user picks in the menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Start,
    Stop,
    Open,
    Quit,
}

/// The icon's look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Idle,
    Recording,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    /// A line that can be picked (greyed out if `active` is false).
    Choice { text: String, choice: Choice, active: bool },
    /// The recording's information line, never picked: it follows the clock.
    Info(String),
    /// A note, never picked, that stays as it is.
    Note(String),
    Separator,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Menu {
    pub icon: Icon,
    pub lines: Vec<Line>,
}

/// The icon and its menu for a state of the app.
pub fn menu(state: State) -> Menu {
    let line = |text: &str, choice, active| Line::Choice { text: text.into(), choice, active };
    let (icon, mut lines) = match state {
        State::Ready { possible, .. } => (Icon::Idle, vec![line("Démarrer l'enregistrement", Choice::Start, possible)]),
        State::Recording { duration, .. } => (Icon::Recording, vec![Line::Info(duration_text(duration)), line("Arrêter l'enregistrement", Choice::Stop, true)]),
    };
    lines.push(Line::Separator);
    // What waits for the user, just above the way to them.
    match state.waiting() {
        0 => {}
        1 => lines.push(Line::Note("Fin de réunion à confirmer".into())),
        n => lines.push(Line::Note(format!("{n} fins de réunion à confirmer"))),
    }
    lines.extend([line("Ouvrir Greffier", Choice::Open, true), Line::Separator, line("Quitter Greffier", Choice::Quit, can_quit(state))]);
    Menu { icon, lines }
}

/// Whether Greffier can be quit: quitting during a recording would cut it off, stop it first.
fn can_quit(state: State) -> bool {
    matches!(state, State::Ready { .. })
}

/// What the user picks in the application menu that Greffier does itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppChoice {
    /// Opens the settings page, showing the window if it was closed.
    Settings,
    Quit,
}

/// What macOS does itself in the application menu (AppKit's standard actions).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standard {
    /// The About panel: name, version and icon of the app.
    About,
    Hide,
    HideOthers,
    ShowAll,
}

/// A key equivalent: ⌘ and `key`, with ⌥ when `option`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    pub key: char,
    pub option: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AppLine {
    /// One of Greffier's choices (greyed out if `active` is false).
    Choice { text: String, choice: AppChoice, key: Option<Key>, active: bool },
    /// One of macOS's actions, greyed out by macOS when it can't be done (« Tout afficher » with
    /// no app hidden).
    Standard { text: String, action: Standard, key: Option<Key> },
    /// The Services submenu, which macOS fills.
    Services(String),
    Separator,
}

/// The application menu for a state of the app: the items of every Mac app's, in French, with
/// « Réglages… ».
///
/// Quit stays active during a recording, unlike in the menu bar icon's menu: ⌘Q is its key
/// equivalent, and AppKit swallows the key of a greyed out item without a word. Chosen, Greffier
/// refuses it and says why in the window (`presence::quit_allowed`). The icon's menu shows the
/// recording itself, with « Arrêter l'enregistrement » right above its greyed out Quit.
pub fn app_menu(_state: State) -> Vec<AppLine> {
    let cmd = |key| Some(Key { key, option: false });
    let choice = |text: &str, choice, key, active| AppLine::Choice { text: text.into(), choice, key, active };
    let standard = |text: &str, action, key| AppLine::Standard { text: text.into(), action, key };
    vec![
        standard("À propos de Greffier", Standard::About, None),
        AppLine::Separator,
        choice("Réglages…", AppChoice::Settings, cmd(','), true),
        AppLine::Separator,
        AppLine::Services("Services".into()),
        AppLine::Separator,
        standard("Masquer Greffier", Standard::Hide, cmd('h')),
        standard("Masquer les autres", Standard::HideOthers, Some(Key { key: 'h', option: true })),
        standard("Tout afficher", Standard::ShowAll, None),
        AppLine::Separator,
        choice("Quitter Greffier", AppChoice::Quit, cmd('q'), true),
    ]
}

/// The recording's information line: "Enregistrement en cours · 0:12:34".
pub fn duration_text(duration: f64) -> String {
    let t = duration.max(0.0) as u64;
    format!("Enregistrement en cours · {}:{:02}:{:02}", t / 3600, (t / 60) % 60, t % 60)
}

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::{AppMenu, MenubarIcon, window_seen};

/// Elsewhere than on macOS, the window is taken as seen.
#[cfg(not(target_os = "macos"))]
pub fn window_seen() -> bool {
    true
}
