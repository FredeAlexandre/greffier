//! When Greffier has a window and a Dock icon, and when it stays in the menu bar only.

use greffier_menubar::presence::{AppleEvent, Event, Launch, Step, step};

const OPEN_APPLICATION: u32 = u32::from_be_bytes(*b"oapp");
const OPEN_DOCUMENTS: u32 = u32::from_be_bytes(*b"odoc");
const LAUNCHED_AS_LOGIN_ITEM: u32 = u32::from_be_bytes(*b"lgit");
const LAUNCHED_AS_SERVICE_ITEM: u32 = u32::from_be_bytes(*b"lgsv");

#[test]
fn launched_by_hand_greffier_shows_its_window_with_its_dock_icon() {
    assert_eq!(step(Event::Launched(Launch::ByHand)), Step::ShowWindow);
}

#[test]
fn launched_at_login_greffier_stays_in_the_menu_bar() {
    assert_eq!(step(Event::Launched(Launch::AtLogin)), Step::MenuBarOnly);
}

#[test]
fn launched_in_the_background_by_the_command_line_greffier_stays_in_the_menu_bar() {
    assert_eq!(step(Event::Launched(Launch::InBackground)), Step::MenuBarOnly);
}

#[test]
fn closing_the_window_leaves_the_dock_and_keeps_the_menu_bar_icon() {
    assert_eq!(step(Event::WindowClosed), Step::MenuBarOnly);
}

#[test]
fn asking_for_the_window_brings_it_in_front_with_the_dock_icon() {
    assert_eq!(step(Event::OpenAsked), Step::ShowWindow);
}

#[test]
fn opening_greffier_again_shows_its_window_when_it_was_closed() {
    assert_eq!(step(Event::Reopened { window_shown: false }), Step::ShowWindow);
}

#[test]
fn opening_greffier_again_while_its_window_shows_changes_nothing() {
    assert_eq!(step(Event::Reopened { window_shown: true }), Step::Nothing);
}

#[test]
fn the_launch_apple_event_tells_a_login_launch() {
    let at_login = AppleEvent { id: OPEN_APPLICATION, launched_as: Some(LAUNCHED_AS_LOGIN_ITEM), quit_reason: None };
    assert_eq!(Launch::from_apple_event(Some(at_login)), Launch::AtLogin);
}

#[test]
fn any_other_launch_is_by_hand() {
    let cases = [
        // Finder, Spotlight, Raycast, `open`.
        Some(AppleEvent { id: OPEN_APPLICATION, launched_as: None, quit_reason: None }),
        // Started to open a file: the user wants to see it.
        Some(AppleEvent { id: OPEN_DOCUMENTS, launched_as: Some(LAUNCHED_AS_LOGIN_ITEM), quit_reason: None }),
        Some(AppleEvent { id: OPEN_APPLICATION, launched_as: Some(LAUNCHED_AS_SERVICE_ITEM), quit_reason: None }),
        // From a terminal (`cargo run`): no Apple event.
        None,
    ];
    for event in cases {
        assert_eq!(Launch::from_apple_event(event), Launch::ByHand, "{event:?}");
    }
}

// --- Quitting ---------------------------------------------------------------------------------

use greffier_menubar::presence::{QuitAsked, quit_allowed};

const QUIT_APPLICATION: u32 = u32::from_be_bytes(*b"quit");

#[test]
fn greffier_quits_when_no_recording_runs() {
    for asked in [QuitAsked::ByUser, QuitAsked::SessionEnds] {
        assert!(quit_allowed(asked, false), "{asked:?}");
    }
}

#[test]
fn the_user_cannot_quit_greffier_during_a_recording() {
    assert!(!quit_allowed(QuitAsked::ByUser, true));
}

#[test]
fn a_logout_restart_or_shutdown_is_never_held_up_by_a_recording() {
    assert!(quit_allowed(QuitAsked::SessionEnds, true));
}

#[test]
fn the_quit_apple_event_tells_a_session_ending_from_a_quit_by_the_user() {
    let quit = |reason: Option<&[u8; 4]>| QuitAsked::from_apple_event(Some(AppleEvent { id: QUIT_APPLICATION, launched_as: None, quit_reason: reason.map(|r| u32::from_be_bytes(*r)) }));
    // The keyAEQuitReasons of AERegistry.h: kAEReallyLogOut, kAERestart, kAEShutDown, kAEQuitAll.
    for reason in [b"rlgo", b"rest", b"shut", b"quia"] {
        assert_eq!(quit(Some(reason)), QuitAsked::SessionEnds, "{}", String::from_utf8_lossy(reason));
    }
    // Events sent to loginwindow, never a quit reason: kAELogOut, kAEShowRestartDialog, kAEShowShutdownDialog.
    for reason in [b"logo", b"rrst", b"rsdn"] {
        assert_eq!(quit(Some(reason)), QuitAsked::ByUser, "{}", String::from_utf8_lossy(reason));
    }
    // AppleScript `quit`, `osascript`, another app.
    assert_eq!(quit(None), QuitAsked::ByUser);
    // ⌘Q, the Dock's Quit: no Apple event.
    assert_eq!(QuitAsked::from_apple_event(None), QuitAsked::ByUser);
}

// --- The Dock icon follows the window, without flipping faster than the Dock keeps up ----------

use greffier_menubar::presence::{CLOSED_FOR, Dock, DockStep, MIN_GAP, dock};

/// The Dock as it stands: the window open or not (for `window_for` seconds), the Dock icon shown
/// or not (since the last change, `flipped` seconds ago).
fn at(window_open: bool, window_for: f64, icon: bool, flipped: f64) -> DockStep {
    dock(Dock { window_open, window_for, icon, since_flip: flipped })
}

#[test]
fn an_open_window_gets_its_dock_icon_at_once() {
    assert_eq!(at(true, 0.0, false, f64::INFINITY), DockStep::ShowIcon);
    assert_eq!(at(true, 0.0, true, 0.0), DockStep::Keep);
}

#[test]
fn a_closed_window_takes_the_dock_icon_away_only_once_it_stays_closed() {
    assert_eq!(at(false, 0.0, true, f64::INFINITY), DockStep::WaitFor(CLOSED_FOR));
    assert_eq!(at(false, CLOSED_FOR, true, f64::INFINITY), DockStep::HideIcon);
    assert_eq!(at(false, 1.0, false, 0.0), DockStep::Keep);
}

#[test]
fn a_window_reopened_right_after_closing_never_flips_the_dock_icon() {
    // Closed, then open again before `CLOSED_FOR`: the icon was never taken away.
    assert_eq!(at(true, 0.01, true, 7.0), DockStep::Keep);
}

#[test]
fn the_dock_icon_never_flips_twice_within_min_gap() {
    // Hidden a moment ago, the window opens again: the icon comes back once the gap has passed.
    assert_eq!(at(true, 0.0, false, 0.05), DockStep::WaitFor(MIN_GAP - 0.05));
    assert_eq!(at(true, 0.2, false, MIN_GAP), DockStep::ShowIcon);
    // Shown a moment ago, the window closes for good: the later of the two waits.
    assert_eq!(at(false, CLOSED_FOR, true, 0.0), DockStep::WaitFor(MIN_GAP));
}

#[test]
fn at_a_login_launch_the_icon_goes_at_once() {
    // No window has ever shown: closed for ever.
    assert_eq!(at(false, f64::INFINITY, true, f64::INFINITY), DockStep::HideIcon);
}
