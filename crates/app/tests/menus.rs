//! The menu bar's menus: what the application menu's own choices do, and Rune's Édition and
//! Fenêtre menus named in French. AppKit draws them (checked in the app itself); here, what they do
//! and say.

mod support;

use greffier::{AppChoice, Page, rune_label};
use greffier_core::Status;
use rune::Label;
use support::*;

#[test]
fn reglages_in_the_application_menu_opens_the_settings_page_from_a_recording() {
    let mut rt = app_on(demo_core());
    let id = state(&mut rt, |s| s.core.recordings().iter().find(|m| m.status == Status::Done).expect("a processed recording").id);
    tap(&mut rt, &format!("m{id}"));
    assert!(state(&mut rt, |s| s.page == Page::Recording(id)));

    rt.update(|s, _| s.choose_in_app_menu(AppChoice::Settings));
    settle(&mut rt);
    wait_for_motion(&mut rt);

    assert!(state(&mut rt, |s| s.page == Page::Settings));
    assert!(shown(&rt, "process-on-stop"), "the settings page is drawn");
}

#[test]
fn runes_edit_and_window_menus_are_named_in_french_and_the_apps_own_menu_keeps_its_name() {
    let names = |labels: &[Label<'_>]| labels.iter().map(|&l| rune_label(l)).collect::<Vec<_>>();
    let french = |texts: &[&str]| texts.iter().map(|t| Some(t.to_string())).collect::<Vec<_>>();

    assert_eq!(names(&[Label::Menu("Edit"), Label::Menu("Window")]), french(&["Édition", "Fenêtre"]));
    assert_eq!(
        names(&[Label::Undo, Label::Redo, Label::Cut, Label::Copy, Label::Paste, Label::SelectAll]),
        french(&["Annuler", "Rétablir", "Couper", "Copier", "Coller", "Tout sélectionner"])
    );
    assert_eq!(names(&[Label::Minimize, Label::Close]), french(&["Placer dans le Dock", "Fermer"]));
    assert_eq!(rune_label(Label::Menu("Fichier")), None, "Rune titles « Fichier » with the name it is given");
}
