//! The « Ouvrir Greffier au démarrage du Mac » setting: what its switch shows for each state of
//! the login item, and what a click on it does.

use greffier_menubar::login::{Action, Status, toggle, switch};

#[test]
fn the_switch_is_on_only_while_macos_opens_greffier_at_login() {
    assert!(switch(Status::On).on);
    for status in [Status::Off, Status::NeedsApproval, Status::Unavailable] {
        assert!(!switch(status).on, "{status:?}");
    }
}

#[test]
fn a_click_registers_or_unregisters_the_login_item() {
    assert_eq!(toggle(Status::Off), Action::Register);
    assert_eq!(toggle(Status::On), Action::Unregister);
}

#[test]
fn turned_off_in_system_settings_a_click_opens_them_and_says_why() {
    assert_eq!(toggle(Status::NeedsApproval), Action::OpenSystemSettings);
    let s = switch(Status::NeedsApproval);
    assert!(s.available);
    assert!(s.note.is_some());
}

#[test]
fn outside_the_installed_app_the_switch_is_greyed_out_and_says_why() {
    let s = switch(Status::Unavailable);
    assert!(!s.available);
    assert!(s.note.is_some());
    assert_eq!(toggle(Status::Unavailable), Action::Nothing);
}

#[test]
fn on_or_off_the_switch_needs_no_note() {
    for status in [Status::On, Status::Off] {
        let s = switch(status);
        assert!(s.available && s.note.is_none(), "{status:?}");
    }
}
