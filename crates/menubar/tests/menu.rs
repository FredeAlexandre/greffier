//! What the menu bar icon shows, depending on the app's state.

use greffier_menubar::{Choice, State, Icon, Line, menu};

fn choice(text: &str, choice: Choice) -> Line {
    Line::Choice { text: text.into(), choice, active: true }
}

#[test]
fn when_idle_the_menu_offers_to_start_and_open_greffier() {
    let m = menu(State::Ready { possible: true, waiting: 0 });
    assert_eq!(m.icon, Icon::Idle);
    assert_eq!(
        m.lines,
        vec![
            choice("Démarrer l'enregistrement", Choice::Start),
            Line::Separator,
            choice("Ouvrir Greffier", Choice::Open),
            Line::Separator,
            choice("Quitter Greffier", Choice::Quit),
        ]
    );
}

#[test]
fn while_capturing_the_icon_changes_and_the_menu_shows_the_duration() {
    let m = menu(State::Capturing { duration: 754.6, waiting: 0 });
    assert_eq!(m.icon, Icon::Capturing);
    assert_eq!(m.lines[0], Line::Info("Enregistrement en cours · 0:12:34".into()));
    assert_eq!(m.lines[1], choice("Arrêter l'enregistrement", Choice::Stop));
    assert!(m.lines.contains(&choice("Ouvrir Greffier", Choice::Open)));
    assert!(!m.lines.iter().any(|l| matches!(l, Line::Choice { choice: Choice::Start, .. })));
}

#[test]
fn duration_switches_to_hours() {
    let m = menu(State::Capturing { duration: 2.0 * 3600.0 + 5.0 * 60.0 + 9.99, waiting: 0 });
    assert_eq!(m.lines[0], Line::Info("Enregistrement en cours · 2:05:09".into()));
}

#[test]
fn without_recordings_folder_start_is_greyed_out() {
    let m = menu(State::Ready { possible: false, waiting: 0 });
    assert_eq!(m.lines[0], Line::Choice { text: "Démarrer l'enregistrement".into(), choice: Choice::Start, active: false });
    assert!(m.lines.contains(&choice("Ouvrir Greffier", Choice::Open)));
}

#[test]
fn cannot_quit_from_the_menu_during_a_capture() {
    let m = menu(State::Capturing { duration: 3.0, waiting: 0 });
    assert!(m.lines.contains(&Line::Choice { text: "Quitter Greffier".into(), choice: Choice::Quit, active: false }));
}

#[test]
fn recordings_waiting_for_their_trim_are_noted_above_open_greffier() {
    // Stopped from the menu bar or the shortcut, the window closed: processing waits for the
    // answer to the proposed end.
    let m = menu(State::Ready { possible: true, waiting: 1 });
    assert_eq!(
        m.lines,
        vec![
            choice("Démarrer l'enregistrement", Choice::Start),
            Line::Separator,
            Line::Note("Fin de réunion à confirmer".into()),
            choice("Ouvrir Greffier", Choice::Open),
            Line::Separator,
            choice("Quitter Greffier", Choice::Quit),
        ]
    );
    let m = menu(State::Capturing { duration: 3.0, waiting: 2 });
    assert!(m.lines.contains(&Line::Note("2 fins de réunion à confirmer".into())), "{:?}", m.lines);
}
