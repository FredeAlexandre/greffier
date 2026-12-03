//! The application menu (the menu bar's « Greffier » menu): the items of every Mac app's, in
//! French, with « Réglages… ».

use greffier_menubar::{AppChoice, AppLine, Key, Standard, State, app_menu};

fn cmd(key: char) -> Option<Key> {
    Some(Key { key, option: false })
}

fn standard(text: &str, action: Standard, key: Option<Key>) -> AppLine {
    AppLine::Standard { text: text.into(), action, key }
}

fn choice(text: &str, choice: AppChoice, key: Option<Key>, active: bool) -> AppLine {
    AppLine::Choice { text: text.into(), choice, key, active }
}

#[test]
fn the_application_menu_has_the_items_of_every_mac_app_in_french_and_the_settings() {
    assert_eq!(
        app_menu(State::Ready { possible: true, waiting: 0 }),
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
    );
}

#[test]
fn quit_stays_active_during_a_recording_so_that_cmd_q_reaches_greffier_which_says_why_it_refuses() {
    let active = |state, wanted| {
        app_menu(state).into_iter().find_map(|l| match l {
            AppLine::Choice { choice, active, .. } if choice == wanted => Some(active),
            _ => None,
        })
    };
    assert_eq!(active(State::Ready { possible: false, waiting: 0 }, AppChoice::Quit), Some(true), "without a meetings folder yet");
    // AppKit doesn't run a greyed out item's key equivalent, nor says anything: ⌘Q would do
    // nothing. Greffier refuses it itself, with a toast (the app's tests).
    assert_eq!(active(State::Recording { duration: 12.0, waiting: 0 }, AppChoice::Quit), Some(true));
    assert_eq!(active(State::Recording { duration: 12.0, waiting: 0 }, AppChoice::Settings), Some(true));
}

#[test]
fn no_two_items_share_a_key_equivalent() {
    let keys: Vec<Key> = app_menu(State::Ready { possible: true, waiting: 0 })
        .into_iter()
        .filter_map(|l| match l {
            AppLine::Choice { key, .. } | AppLine::Standard { key, .. } => key,
            _ => None,
        })
        .collect();
    for (i, k) in keys.iter().enumerate() {
        assert!(!keys[i + 1..].contains(k), "{k:?} twice");
    }
}
