//! The recordings library: the sidebar's periods, the ⌘K search, the right-click menu on a recording,
//! deleting a recording and changing its title (cycle 1 QA, G1 to G5).

mod support;

use greffier::{App, Page, Period, Place, Tab, period, place};
use greffier_core::fake::FakeTrash;
use greffier_core::search::{Location, SearchResult};
use greffier_core::{DateTime, Greffier, RecordingId, Stage, Status, demo};
use rune::color::{srgb_decode, srgb_encode};
use rune::{Color, ElementInfo, Key, Runtime};
use support::*;

// --- G1: the sidebar's sections ------------------------------------------------------------------

#[test]
fn recordings_are_grouped_by_day_then_by_week_starting_on_monday() {
    let wednesday = DateTime::new(2026, 11, 18, 10, 0);
    let on = |day: u8| DateTime::new(2026, 11, day, 9, 0);

    assert_eq!(period(on(18), wednesday), Period::Today);
    assert_eq!(period(on(17), wednesday), Period::Yesterday);
    assert_eq!(period(on(16), wednesday), Period::ThisWeek, "Monday is this week");
    assert_eq!(period(on(15), wednesday), Period::LastWeek, "Sunday is last week");
    assert_eq!(period(on(9), wednesday), Period::LastWeek, "last week's Monday");
    assert_eq!(period(on(8), wednesday), Period::Earlier);
}

#[test]
fn on_a_monday_yesterday_is_yesterday_not_last_week() {
    let monday = DateTime::new(2026, 11, 16, 10, 0);
    let on = |day: u8| DateTime::new(2026, 11, day, 9, 0);

    assert_eq!(period(on(15), monday), Period::Yesterday);
    assert_eq!(period(on(9), monday), Period::LastWeek);
    assert_eq!(period(on(8), monday), Period::Earlier);
}

#[test]
fn each_recording_of_the_sidebar_sits_in_the_section_of_its_place() {
    let mut rt = app_on(demo_core());
    let expected: Vec<(RecordingId, &str)> = state(&mut rt, |s| {
        let today = s.core.today();
        let section = |m: &greffier_core::Recording| match place(m, today) {
            Place::Pinned => "sec-pinned",
            Place::ToReview => "sec-to-review",
            Place::Period(Period::Today) => "sec-today",
            Place::Period(Period::Yesterday) => "sec-yesterday",
            Place::Period(Period::ThisWeek) => "sec-this-week",
            Place::Period(Period::LastWeek) => "sec-last-week",
            Place::Period(Period::Earlier) => "sec-earlier",
        };
        s.core.recordings().iter().map(|m| (m.id, section(m))).collect()
    });
    let sections: Vec<&str> = expected.iter().map(|(_, p)| *p).collect();
    assert!(sections.iter().any(|p| *p != sections[0]), "the demo spans several sections");
    assert!(sections.contains(&"sec-to-review"), "a recording to process waits in « À revoir »");

    let elements = rt.elements();
    for (id, section) in expected {
        let row = elements.iter().find(|e| e.key.as_deref() == Some(&format!("m{id}"))).unwrap_or_else(|| panic!("recording {id} in the sidebar"));
        assert!(row.path.contains(&format!("/{section}/")), "recording {id} belongs to {section}: {}", row.path);
    }
}

/// The contrast ratio (WCAG) of `ink` laid over the opaque `bg`, blended in sRGB as the window does.
fn contrast(ink: Color, bg: Color) -> f32 {
    let laid = |i: f32, b: f32| srgb_decode(srgb_encode(i) * ink.a + srgb_encode(b) * (1.0 - ink.a));
    let ink = Color { r: laid(ink.r, bg.r), g: laid(ink.g, bg.g), b: laid(ink.b, bg.b), a: 1.0 };
    let (hi, lo) = if ink.luminance() > bg.luminance() { (ink, bg) } else { (bg, ink) };
    (hi.luminance() + 0.05) / (lo.luminance() + 0.05)
}

#[test]
fn a_section_title_is_dimmer_than_its_recordings_in_both_appearances() {
    let mut rt = app_on(demo_core());
    let ids: Vec<RecordingId> = state(&mut rt, |s| s.core.recordings().iter().map(|m| m.id).collect());
    tap(&mut rt, &format!("m{}", ids[1]));
    let other = format!("/m{}/", ids[2]);
    let selected = format!("/m{}/", ids[1]);
    for dark in [false, true] {
        rt.set_system_dark(dark);
        // Colours ease to their new value: let them land.
        wait_for_motion(&mut rt);
        let elements = rt.elements();
        // What a text is drawn on: its nearest opaque ancestor (the open recording's fill is not).
        let backdrop = |mut i: usize| loop {
            match elements[i].parent {
                Some(p) if elements[p].fill.a < 1.0 => i = p,
                Some(p) => break elements[p].fill,
                None => panic!("{} lies on nothing opaque", elements[i].path),
            }
        };
        let ink = |what: &str, found: &dyn Fn(&ElementInfo) -> bool| {
            let i = elements.iter().position(|e| !e.exiting && e.path.contains("/sidebar-list/") && found(e)).unwrap_or_else(|| panic!("{what} in the sidebar"));
            contrast(elements[i].text_color.unwrap_or_else(|| panic!("{what} has a colour")), backdrop(i))
        };
        let in_title = |e: &ElementInfo| e.parent.is_some_and(|p| elements[p].key.as_deref() == Some("section-title"));
        let title = ink("a section's title", &|e| e.key.is_none() && e.text.is_some() && in_title(e));
        let count = ink("a section's count", &|e| e.key.as_deref() == Some("count"));
        let recording = ink("a recording's title", &|e| e.key.as_deref() == Some("label") && e.path.contains(&other));
        let subtitle = ink("a recording's subtitle", &|e| e.key.as_deref() == Some("subtitle") && e.path.contains(&other));
        let open = ink("the open recording's title", &|e| e.key.as_deref() == Some("label") && e.path.contains(&selected));

        let look = if dark { "dark" } else { "light" };
        assert!(title < recording, "{look}: a section's title is dimmer than its recordings' titles");
        assert!(count <= title, "{look}: a section's count is no brighter than its title");
        assert!(title < subtitle, "{look}: a section's title is dimmer than a recording's subtitle");
        assert!(subtitle < recording, "{look}: a recording's subtitle is dimmer than its title");
        assert!(recording < open, "{look}: the open recording's title stands out from the others");
        assert!(title >= 3.0 && count >= 3.0, "{look}: a section's title ({title:.2}:1) and count ({count:.2}:1) stay readable");
    }
}

// --- G2: the ⌘K search --------------------------------------------------------------------------

/// A word of the recordings whose first search result is found at `location`, at a moment after the
/// recording's start, with that result.
fn a_word_found_first_in(core: &Greffier, location: Location) -> (String, SearchResult) {
    let texts: Vec<String> = core
        .recordings()
        .iter()
        .flat_map(|m| match location {
            Location::Transcription => m.utterances.iter().map(|u| u.text.clone()).collect::<Vec<_>>(),
            _ => vec![m.summary.clone()],
        })
        .collect();
    texts
        .iter()
        .flat_map(|t| t.split(|c: char| !c.is_alphabetic()))
        .filter(|w| w.chars().count() >= 7)
        .find_map(|w| {
            let first = core.search(w).into_iter().next()?;
            (first.location == location && first.instant.is_some_and(|t| t > 0.0)).then(|| (w.to_string(), first))
        })
        .unwrap_or_else(|| panic!("a word found first in {location:?}"))
}

#[test]
fn return_in_the_search_opens_the_recording_at_the_utterance_found() {
    let mut rt = app_on(demo_core());
    let (word, found) = state(&mut rt, |s| a_word_found_first_in(&s.core, Location::Transcription));

    press(&mut rt, cmd('k'));
    assert!(state(&mut rt, |s| s.search.is_some()), "⌘K opens the search");
    type_text(&mut rt, &word);
    press(&mut rt, named(Key::Enter));

    state(&mut rt, |s| {
        assert!(s.search.is_none(), "the search closes");
        assert!(s.page == Page::Recording(found.recording));
        assert!(s.tab == Tab::Transcript);
        assert_eq!(Some(s.pos), found.instant);
    });
}

#[test]
fn a_click_on_a_summary_result_shows_the_summary_at_its_topic() {
    let mut rt = app_on(demo_core());
    let (word, found) = state(&mut rt, |s| a_word_found_first_in(&s.core, Location::Summary));
    // Given its recording open on another tab.
    tap(&mut rt, &format!("m{}", found.recording));
    press(&mut rt, cmd('2'));
    assert!(state(&mut rt, |s| s.tab == Tab::Transcript));

    press(&mut rt, cmd('k'));
    type_text(&mut rt, &word);
    wait_for_motion(&mut rt);
    tap(&mut rt, "hit0");

    state(&mut rt, |s| {
        assert!(s.search.is_none());
        assert!(s.page == Page::Recording(found.recording));
        assert!(s.tab == Tab::Summary);
        assert_eq!(Some(s.pos), found.instant);
    });
}

// --- G3: the right-click menu -------------------------------------------------------------------

/// The most recent processed recording with a transcription and a summary.
fn a_done_recording(rt: &mut Runtime<App>) -> RecordingId {
    state(rt, |s| s.core.recordings().iter().find(|m| m.status == Status::Done && !m.utterances.is_empty() && !m.summary.is_empty()).expect("a processed recording").id)
}

#[test]
fn open_in_the_right_click_menu_opens_the_recording() {
    let mut rt = app_on(demo_core());
    let id = a_done_recording(&mut rt);

    secondary_tap(&mut rt, &format!("m{id}"));
    assert!(state(&mut rt, |s| s.menu.is_some_and(|(m, _)| m == id)), "the menu is about that recording");
    choose(&mut rt, &format!("menu{id}"), "Ouvrir");

    state(&mut rt, |s| {
        assert!(s.page == Page::Recording(id));
        assert!(s.tab == Tab::Summary);
        assert!(s.menu.is_none());
    });
}

#[test]
fn read_the_transcript_in_the_right_click_menu_opens_the_transcript_tab() {
    let mut rt = app_on(demo_core());
    let id = a_done_recording(&mut rt);

    secondary_tap(&mut rt, &format!("m{id}"));
    choose(&mut rt, &format!("menu{id}"), "Lire la transcription");

    state(&mut rt, |s| {
        assert!(s.page == Page::Recording(id));
        assert!(s.tab == Tab::Transcript);
    });
}

#[test]
fn redo_the_summary_in_the_right_click_menu_queues_the_summary_only() {
    let mut rt = app_on(demo_core());
    let id = a_done_recording(&mut rt);

    secondary_tap(&mut rt, &format!("m{id}"));
    choose(&mut rt, &format!("menu{id}"), "Refaire le bilan");

    state(&mut rt, |s| {
        let m = s.core.recording(id).expect("the recording");
        assert_eq!(queued_at(&m.status), Some(Stage::Summary));
        assert!(s.menu.is_none());
    });
}

#[test]
fn process_in_the_right_click_menu_queues_a_recording_to_process() {
    let mut rt = app_on(demo_core());
    let id = state(&mut rt, |s| s.core.recordings().iter().find(|m| m.status == Status::ToProcess).expect("a recording to process").id);

    secondary_tap(&mut rt, &format!("m{id}"));
    choose(&mut rt, &format!("menu{id}"), "Transcrire et faire le bilan");

    assert_eq!(state(&mut rt, |s| queued_at(&s.core.recording(id).expect("the recording").status)), Some(Stage::Transcription));
}

#[test]
fn copy_the_summary_puts_the_summary_markdown_on_the_clipboard() {
    let mut rt = app_on(demo_core());
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    let id = a_done_recording(&mut rt);
    let summary = state(&mut rt, |s| s.core.recording(id).expect("the recording").summary.clone());

    secondary_tap(&mut rt, &format!("m{id}"));
    choose(&mut rt, &format!("menu{id}"), "Copier le bilan en Markdown");

    assert_eq!(clipboard.text().as_deref().map(String::as_str), Some(summary.as_str()));
    state(&mut rt, |s| {
        assert!(s.toast.is_some(), "a toast says it is copied");
        assert!(s.menu.is_none());
    });
}

// --- G4: deleting a recording ---------------------------------------------------------------------

/// The core tests' sample recordings, on disk, with this trash.
fn library_on_disk(trash: &FakeTrash) -> Runtime<App> {
    let trash = trash.clone();
    app_on(Greffier::open(fixtures_folder(), adapters_with(|a| a.trash = Box::new(trash))))
}

#[test]
fn deleting_from_the_right_click_menu_sends_the_folder_to_the_trash_once_confirmed() {
    let trash = FakeTrash::new();
    let mut rt = library_on_disk(&trash);
    let (id, folder) = state(&mut rt, |s| {
        let m = &s.core.recordings()[0];
        (m.id, s.core.recording_folder(m.id).expect("its folder"))
    });
    tap(&mut rt, &format!("m{id}"));

    secondary_tap(&mut rt, &format!("m{id}"));
    choose(&mut rt, &format!("menu{id}"), "Supprimer…");
    assert_eq!(state(&mut rt, |s| s.confirm_delete), Some(id), "the deletion is asked first");
    assert!(trash.trashed().is_empty(), "nothing is trashed before the answer");
    wait_for_motion(&mut rt);
    tap(&mut rt, "del-ok");

    assert_eq!(trash.trashed(), [folder]);
    state(&mut rt, |s| {
        assert!(s.core.recording(id).is_none());
        assert!(s.confirm_delete.is_none());
        assert!(s.page == Page::Overview, "the deleted recording's page is left");
    });
    assert!(!shown(&rt, &format!("m{id}")), "gone from the sidebar");
}

#[test]
fn command_backspace_asks_before_deleting_the_open_recording_and_cancel_keeps_it() {
    let trash = FakeTrash::new();
    let mut rt = library_on_disk(&trash);
    let id = state(&mut rt, |s| s.core.recordings()[0].id);
    tap(&mut rt, &format!("m{id}"));

    press(&mut rt, rune::KeyEvent { key: Key::Backspace, mods: rune::Mods { cmd: true, ..rune::Mods::default() } });
    assert_eq!(state(&mut rt, |s| s.confirm_delete), Some(id));
    wait_for_motion(&mut rt);
    tap(&mut rt, "del-cancel");

    assert!(trash.trashed().is_empty());
    state(&mut rt, |s| {
        assert!(s.confirm_delete.is_none());
        assert!(s.core.recording(id).is_some());
        assert!(s.page == Page::Recording(id));
    });
}

// --- G5: changing the title ---------------------------------------------------------------------

#[test]
fn a_click_on_the_title_renames_the_recording_with_what_is_typed() {
    let mut rt = app_on(Greffier::open(fixtures_folder(), demo::adapters()));
    let id = state(&mut rt, |s| s.core.recordings()[0].id);
    tap(&mut rt, &format!("m{id}"));

    wait_for_motion(&mut rt);

    tap(&mut rt, "recording-title");
    assert!(state(&mut rt, |s| s.rename.as_ref().is_some_and(|r| r.recording == id)), "the title window opens on this recording");
    wait_for_motion(&mut rt);
    press(&mut rt, cmd('a'));
    type_text(&mut rt, "Point budget");
    tap(&mut rt, "rename-ok");

    state(&mut rt, |s| {
        assert!(s.rename.is_none());
        assert_eq!(s.core.recording(id).expect("the recording").title, "Point budget");
    });
}

