//! Who gets the keyboard on a recording's page: after a click in the sidebar, a tab change
//! (cycle 1 QA, fixed in `fcd0680`) or a click on the speed selector (#37), Space and the arrows
//! drive playback; after a click on −10 s or +10 s, Space plays or pauses (#38).

mod support;

use greffier::{Page, Tab};
use greffier_core::{RecordingId, Status};
use rune::Key;
use support::*;

/// The first processed recording of the prototype's data.
fn a_done_recording(rt: &mut rune::Runtime<greffier::App>) -> RecordingId {
    state(rt, |s| s.core.recordings().iter().find(|m| m.status == Status::Done && !m.utterances.is_empty()).expect("a processed recording").id)
}

#[test]
fn space_after_a_click_in_the_sidebar_plays_the_recording() {
    let mut rt = app_on(demo_core());
    let id = a_done_recording(&mut rt);

    tap(&mut rt, &format!("m{id}"));
    press(&mut rt, key(' '));
    wait(&mut rt, 1.0);

    state(&mut rt, |s| {
        assert!(s.page == Page::Recording(id));
        assert!(s.playing, "Space plays the recording just opened from the sidebar");
        assert!(s.pos > 0.5, "playback moves forward: {}", s.pos);
    });
}

#[test]
fn space_after_leaving_the_speaker_name_field_with_a_tab_change_plays_without_going_full_screen() {
    let mut rt = app_on(demo_core());
    let id = a_done_recording(&mut rt);
    tap(&mut rt, &format!("m{id}"));
    press(&mut rt, cmd('4'));
    rt.update(|s, _| s.start_naming(1));
    settle(&mut rt);

    press(&mut rt, cmd('2'));
    press(&mut rt, key(' '));

    state(&mut rt, |s| {
        assert!(s.tab == Tab::Transcript);
        assert!(s.playing);
        assert!(!s.fullscreen);
    });
}

#[test]
fn the_arrows_move_playback_ten_seconds() {
    let mut rt = app_on(demo_core());
    let id = a_done_recording(&mut rt);
    tap(&mut rt, &format!("m{id}"));
    rt.update(|s, _| s.seek(60.0));

    press(&mut rt, named(Key::Right));
    assert!((state(&mut rt, |s| s.pos) - 70.0).abs() < 0.01);
    press(&mut rt, named(Key::Left));
    press(&mut rt, named(Key::Left));
    assert!((state(&mut rt, |s| s.pos) - 50.0).abs() < 0.01);
}

/// ⌘2 then Space (#24), with focus first left on a control of the page: the speed
/// selector, reached with Tab, keeps it and would take Space.
#[test]
fn space_after_a_tab_change_plays_even_when_a_control_of_the_page_had_focus() {
    let mut rt = app_on(demo_core());
    let id = a_done_recording(&mut rt);
    tap(&mut rt, &format!("m{id}"));
    wait(&mut rt, 0.5);
    tab_to_the_speed_selector(&mut rt);
    press(&mut rt, named(Key::Right));
    assert!(rt.has_focus(), "the speed selector has focus");
    assert_eq!(state(&mut rt, |s| s.speed), 1, "→ picked 1,5×");

    press(&mut rt, cmd('2'));
    press(&mut rt, key(' '));

    state(&mut rt, |s| {
        assert!(s.tab == Tab::Transcript);
        assert!(s.playing, "Space plays");
        assert_eq!(s.speed, 1, "the speed picker did not take Space");
    });
}

/// A decision starts playback, then on the Transcript tab Space pauses
/// it where it is.
#[test]
fn space_pauses_the_playback_a_decision_started() {
    let mut rt = app_on(demo_core());
    let id = state(&mut rt, |s| s.core.recordings().iter().find(|m| m.status == Status::Done && m.decisions.len() > 2).expect("a recording with decisions").id);
    tap(&mut rt, &format!("m{id}"));
    wait(&mut rt, 0.5);
    let decision = state(&mut rt, |s| s.recording().expect("open").decisions[2].instant);

    tap(&mut rt, "dec2");
    assert!(state(&mut rt, |s| s.playing));
    press(&mut rt, cmd('2'));
    wait(&mut rt, 1.0);
    press(&mut rt, key(' '));
    let paused_at = state(&mut rt, |s| s.pos);
    wait(&mut rt, 1.0);

    state(&mut rt, |s| {
        assert!(s.tab == Tab::Transcript);
        assert!(!s.playing, "paused");
        assert!(s.pos > decision && s.pos == paused_at, "paused where it was: {} after {decision}", s.pos);
    });
}

/// The label of the control that has keyboard focus, as an assistive client reads it.
fn focused_label(rt: &rune::Runtime<greffier::App>) -> Option<String> {
    let tree = rt.accessibility_tree();
    tree.nodes.iter().find(|(id, _)| *id == tree.focus).and_then(|(_, n)| n.label().map(str::to_owned))
}

/// Presses Tab until focus reaches the speed selector, on its selected speed.
fn tab_to_the_speed_selector(rt: &mut rune::Runtime<greffier::App>) {
    for _ in 0..100 {
        press(rt, named(Key::Tab));
        if matches!(focused_label(rt).as_deref(), Some("1×" | "1,5×" | "2×")) {
            return;
        }
    }
    panic!("Tab never reached the speed selector");
}

/// A click on the speed selector (#37) leaves the page its keys: Space plays then pauses at
/// the speed picked, the arrows move playback.
#[test]
fn space_after_a_click_on_the_speed_selector_plays_and_pauses() {
    let mut rt = app_on(demo_core());
    let id = a_done_recording(&mut rt);
    tap(&mut rt, &format!("m{id}"));
    wait(&mut rt, 0.5);

    tap(&mut rt, "speed/segment1");
    press(&mut rt, key(' '));
    state(&mut rt, |s| {
        assert!(s.playing, "Space plays");
        assert_eq!(s.speed, 1, "at 1,5×");
    });
    assert!(!rt.has_focus(), "the click left nothing focused");

    press(&mut rt, key(' '));
    state(&mut rt, |s| {
        assert!(!s.playing, "Space again pauses");
        assert_eq!(s.speed, 1);
    });

    rt.update(|s, _| s.seek(60.0));
    press(&mut rt, named(Key::Right));
    state(&mut rt, |s| {
        assert!((s.pos - 70.0).abs() < 0.01, "→ moves playback, not the speed: {}", s.pos);
        assert_eq!(s.speed, 1);
    });
}

/// Reached with the keyboard, the speed selector keeps focus: the arrows go from speed to speed.
#[test]
fn the_arrows_change_the_speed_once_tab_reached_the_speed_selector() {
    let mut rt = app_on(demo_core());
    let id = a_done_recording(&mut rt);
    tap(&mut rt, &format!("m{id}"));
    wait(&mut rt, 0.5);
    tab_to_the_speed_selector(&mut rt);

    press(&mut rt, named(Key::Right));
    assert_eq!(state(&mut rt, |s| s.speed), 1);
    press(&mut rt, named(Key::Right));
    assert_eq!(state(&mut rt, |s| s.speed), 2);
    assert!(rt.has_focus(), "focus stays on the selector");
    assert_eq!(focused_label(&rt).as_deref(), Some("2×"));
}

/// Clicks the 10 s button keyed `button` at 60 s, then presses Space twice (#38): the button
/// keeps no focus, so Space plays then pauses instead of skipping again. Returns the position
/// after the click.
fn space_after_a_click_on(button: &str) -> f64 {
    let mut rt = app_on(demo_core());
    let id = a_done_recording(&mut rt);
    tap(&mut rt, &format!("m{id}"));
    wait(&mut rt, 0.5);
    rt.update(|s, _| s.seek(60.0));

    tap(&mut rt, button);
    let skipped = state(&mut rt, |s| s.pos);
    press(&mut rt, key(' '));

    state(&mut rt, |s| {
        assert!(s.playing, "Space plays after a click on {button:?}");
        assert!((s.pos - skipped).abs() < 0.5, "Space did not skip again: {} after {skipped}", s.pos);
    });
    press(&mut rt, key(' '));
    assert!(!state(&mut rt, |s| s.playing), "a second Space pauses");
    skipped
}

#[test]
fn space_after_a_click_on_forward_ten_seconds_plays() {
    let skipped = space_after_a_click_on("fwd10");
    assert!((skipped - 70.0).abs() < 0.01, "the click moved forward 10 s: {skipped}");
}

#[test]
fn space_after_a_click_on_back_ten_seconds_plays() {
    let skipped = space_after_a_click_on("back10");
    assert!((skipped - 50.0).abs() < 0.01, "the click moved back 10 s: {skipped}");
}

/// Tabs to the 10 s button keyed `button` at 60 s, then presses Space twice: pressed with Space,
/// the button keeps focus, so each Space skips again, as on any button, and playback stays
/// paused at `expected`.
fn space_on_a_ten_seconds_button_pressed_with_space(button: &str, expected: f64) {
    let mut rt = app_on(demo_core());
    let id = a_done_recording(&mut rt);
    tap(&mut rt, &format!("m{id}"));
    wait(&mut rt, 0.5);
    rt.update(|s, _| s.seek(60.0));
    let mut path: Vec<String> = Vec::new();
    while path.last().map(String::as_str) != Some(button) {
        assert!(path.len() < 50, "Tab never reaches {button:?}: {path:?}");
        press(&mut rt, named(Key::Tab));
        let mut focused = String::new();
        rt.update(|_, tx| focused = tx.focused().unwrap_or_default().to_owned());
        path.push(focused);
    }

    press(&mut rt, key(' '));
    press(&mut rt, key(' '));

    state(&mut rt, |s| {
        assert!(!s.playing, "Space on the focused {button:?} should skip again, not play");
        assert!((s.pos - expected).abs() < 0.01, "two skips of 10 s on {button:?}: {}", s.pos);
    });
}

#[test]
fn space_on_forward_ten_seconds_pressed_with_space_skips_again() {
    space_on_a_ten_seconds_button_pressed_with_space("fwd10", 80.0);
}

#[test]
fn space_on_back_ten_seconds_pressed_with_space_skips_again() {
    space_on_a_ten_seconds_button_pressed_with_space("back10", 40.0);
}
