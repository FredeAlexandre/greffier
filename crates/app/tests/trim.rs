//! Trimming a capture left running (#47): when a long capture stops, the recording's page says
//! Greffier looks for its end, then shows the proposed end on the timeline, which the user drags
//! to adjust; « Recadrer » trims, « Ignorer » keeps the whole media, and only then is the
//! recording processed. After an import, the now-or-later question waits for the same answer.

mod support;

use std::path::PathBuf;

use greffier::{App, Page};
use greffier_core::fake::{FakeAudioLevels, FakeCapture, FakeTrash, FakeTrimmer};
use greffier_core::trim::TrimState;
use greffier_core::{Greffier, RecordingId, Stage, demo};
use rune::Runtime;
use support::*;

/// The capture runs 600 times faster than the clock: 4 s of test make a 40-minute capture,
/// whose call ends at 70 % (the demo's Mac audio), at 28 min.
const SPEED: f64 = 600.0;

fn app_with(trash: &FakeTrash) -> Runtime<App> {
    app_changed(trash, |_| {})
}

/// [`app_with`], the adapters changed further by `change`.
fn app_changed(trash: &FakeTrash, change: impl FnOnce(&mut greffier_core::adapters::Adapters)) -> Runtime<App> {
    let trash = trash.clone();
    app_on(Greffier::with_recordings(
        temp_folder(),
        adapters_with(|a| {
            a.capture = Box::new(FakeCapture::new(SPEED, 60.0));
            a.trash = Box::new(trash);
            change(a);
        }),
        demo::recordings(),
    ))
}

/// The Mac audio holds a call that goes on to the end of the media: no end to find.
fn call_to_the_end(a: &mut greffier_core::adapters::Adapters) {
    a.audio_levels = Box::new(FakeAudioLevels::new(1.5, |r| Ok(Some(demo::mac_audio_levels(r.duration, r.duration)))));
}

/// Turns processing on stop off, with a click in the capture page's settings.
fn without_processing_on_stop(rt: &mut Runtime<App>) {
    state(rt, |s| assert!(s.core.settings().process_on_stop));
    rt.update(|s, _| {
        let mut settings = s.core.settings().clone();
        settings.process_on_stop = false;
        s.command(greffier_core::Command::ChangeSettings(settings));
    });
}

/// Drags the timeline's handle `dx` points along.
fn drag_handle(rt: &mut Runtime<App>, dx: f32) {
    let (x, y) = on_screen(rt, "trim-handle");
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    for step in 1..=10 {
        rt.pointer_move(x + dx * step as f32 / 10.0, y);
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_up(x + dx, y);
    settle(rt);
}

/// Records 40 minutes; returns the recording, whose page is open.
fn record_40_minutes(rt: &mut Runtime<App>) -> RecordingId {
    tap(rt, "record");
    wait(rt, 2400.0 / SPEED);
    tap(rt, "stop");
    let id = state(rt, |s| s.core.recordings()[0].id);
    assert!(state(rt, |s| s.page == Page::Recording(id)), "the recording opens at stop");
    id
}

/// Waits for the analysis (1.5 s in the demo); returns the proposed end.
fn wait_for_proposal(rt: &mut Runtime<App>, id: RecordingId) -> f64 {
    wait(rt, 2.0);
    match state(rt, |s| s.core.trim(id)) {
        Some(TrimState::Proposed { end, .. }) => end,
        other => panic!("no proposal: {other:?}"),
    }
}

fn queued(rt: &mut Runtime<App>, id: RecordingId) -> Option<Stage> {
    state(rt, |s| queued_at(&s.core.recording(id).expect("the recording").status))
}

#[test]
fn the_search_for_the_end_then_the_proposal_hold_the_processing() {
    let mut rt = app_with(&FakeTrash::new());
    let id = record_40_minutes(&mut rt);
    assert!(shown(&rt, "trim-searching"), "the page says the end is looked for");
    assert!(!shown(&rt, "process"));
    assert_eq!(queued(&mut rt, id), None);

    let end = wait_for_proposal(&mut rt, id);
    let call_end = 0.7 * state(&mut rt, |s| s.core.recording(id).expect("the recording").duration);
    assert!((call_end..call_end + 10.0).contains(&end), "proposed {end}, the call ends at {call_end}");
    assert!(shown(&rt, "trim-proposal"));
    assert!(shown(&rt, "trim-handle"), "the proposed end is on the timeline");
    assert!(shown(&rt, "trim-shade"), "the part after it is shaded");
    assert_eq!(queued(&mut rt, id), None, "not processed before the answer");
}

#[test]
fn recadrer_trims_at_the_proposed_end_and_processes_the_recording() {
    let trash = FakeTrash::new();
    let mut rt = app_with(&trash);
    let id = record_40_minutes(&mut rt);
    let end = wait_for_proposal(&mut rt, id);
    let file = state(&mut rt, |s| s.core.media_file(id).expect("its media"));

    tap(&mut rt, "trim-accept");
    wait(&mut rt, 1.5);

    assert_eq!(trash.trashed().iter().map(|p| p.file_name()).collect::<Vec<_>>(), [file.file_name()], "the original goes to the Trash, under its name");
    state(&mut rt, |s| {
        assert_eq!(s.core.recording(id).expect("the recording").duration, end);
        assert_eq!(s.core.trim(id), None);
    });
    assert!(!shown(&rt, "trim-handle"));
    assert!(queued(&mut rt, id).is_some(), "processing on stop is on: the trimmed recording is processed");
}

#[test]
fn ignorer_keeps_the_whole_media_and_processes_it() {
    let trash = FakeTrash::new();
    let mut rt = app_with(&trash);
    let id = record_40_minutes(&mut rt);
    wait_for_proposal(&mut rt, id);
    let duration = state(&mut rt, |s| s.core.recording(id).expect("the recording").duration);

    tap(&mut rt, "trim-decline");

    assert!(trash.trashed().is_empty());
    assert_eq!(state(&mut rt, |s| s.core.recording(id).expect("the recording").duration), duration);
    assert_eq!(queued(&mut rt, id), Some(Stage::Transcription));
    assert!(!shown(&rt, "trim-proposal"));
}

#[test]
fn ignorer_during_the_search_stops_it_and_processes_the_recording() {
    let mut rt = app_with(&FakeTrash::new());
    let id = record_40_minutes(&mut rt);
    wait_for_motion(&mut rt);
    assert_eq!(state(&mut rt, |s| s.core.trim(id)), Some(TrimState::Analyzing));
    tap(&mut rt, "trim-decline");
    assert_eq!(state(&mut rt, |s| s.core.trim(id)), None);
    assert_eq!(queued(&mut rt, id), Some(Stage::Transcription));
}

#[test]
fn dragging_the_handle_moves_the_end_that_recadrer_keeps() {
    let mut rt = app_with(&FakeTrash::new());
    let id = record_40_minutes(&mut rt);
    let found = wait_for_proposal(&mut rt, id);
    let duration = state(&mut rt, |s| s.core.recording(id).expect("the recording").duration);

    // 100 points to the left along the timeline's area.
    let width = rect(&rt, "tl-area")[2];
    let (x, y) = on_screen(&rt, "trim-handle");
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    for step in 1..=10 {
        rt.pointer_move(x - 10.0 * step as f32, y);
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_up(x - 100.0, y);
    settle(&mut rt);

    let moved = state(&mut rt, |s| s.trim_end(id).expect("an end"));
    let expected = found - 100.0 / f64::from(width) * duration;
    assert!((moved - expected).abs() < duration * 0.01, "moved to {moved}, expected about {expected}");
    assert!(state(&mut rt, |s| (s.pos - moved).abs() < 0.5), "the playhead goes to the end chosen");
    assert!(matches!(state(&mut rt, |s| s.core.trim(id)), Some(TrimState::Proposed { end, .. }) if end == found), "nothing trimmed yet");

    tap(&mut rt, "trim-accept");
    wait(&mut rt, 1.5);
    let kept = state(&mut rt, |s| s.core.recording(id).expect("the recording").duration);
    assert!((kept - moved).abs() < 0.01, "kept {kept}, chosen {moved}");
}

/// The texts under the element with this key.
fn texts_in(rt: &Runtime<App>, key: &str) -> Vec<String> {
    let elements = rt.elements();
    let Some(root) = elements.iter().find(|e| !e.exiting && e.key.as_deref() == Some(key)) else { return vec![] };
    let path = root.path.clone();
    elements.iter().filter(|e| !e.exiting && e.path.starts_with(&path)).filter_map(|e| e.text.clone().or_else(|| e.label.clone())).collect()
}

/// « 0:28:05 »: hours, minutes and seconds, as the player says it.
fn is_player_time(t: &str) -> bool {
    let parts: Vec<&str> = t.split(':').collect();
    parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) && parts[1].len() == 2 && parts[2].len() == 2
}

/// « 0:28:05 »: as the player says an instant, its seconds cut, not rounded.
fn said(t: f64) -> String {
    let t = t as u64;
    format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60)
}

#[test]
fn the_card_the_handle_and_the_ruler_say_times_as_the_player_does() {
    let mut rt = app_with(&FakeTrash::new());
    let id = record_40_minutes(&mut rt);
    let found = wait_for_proposal(&mut rt, id);
    let duration = state(&mut rt, |s| s.core.recording(id).expect("the recording").duration);
    let Some(TrimState::Proposed { others, closing: None, .. }) = state(&mut rt, |s| s.core.trim(id)) else { panic!("a proposal set by the others") };

    let card = texts_in(&rt, "trim-proposal").join(" ");
    assert!(card.contains(&format!("Fin de réunion détectée à {}", said(found))), "{card}");
    assert!(card.contains(&format!("L'enregistrement dure {}, mais le son du Mac se tait à {}", said(duration), said(others))), "{card}");
    assert!(card.contains(&format!("garde les {} du début", said(found))), "{card}");
    assert_eq!(texts_in(&rt, "trim-label"), [said(found)]);
    // The ruler of the whole recording too: « 0:10:00 », not « 0:10 », which could be seconds.
    let ruler: Vec<String> = rt.elements().into_iter().filter(|e| !e.exiting && e.path.contains("/tl-ruler/")).filter_map(|e| e.text).collect();
    assert!(!ruler.is_empty() && ruler.iter().all(|t| is_player_time(t)), "{ruler:?}");
    // And the card while the trim runs: what the trimmed media will play to.
    tap(&mut rt, "trim-accept");
    let running = texts_in(&rt, "trim-running").join(" ");
    assert!(running.contains(&format!("L'enregistrement durera {} ;", said(found))), "{running}");
}

#[test]
fn the_card_says_the_user_concluded_after_the_others() {
    // The others' last word at 70 % of the media; the user speaks 20 s more.
    let mut rt = app_changed(&FakeTrash::new(), |a| {
        a.audio_levels = Box::new(FakeAudioLevels::new(1.5, |r| {
            let mut levels = demo::mac_audio_levels(r.duration, 0.7 * r.duration);
            levels.microphone = (0..levels.mac_audio.len())
                .map(|i| {
                    let t = i as f64 * levels.window;
                    if t < 0.7 * r.duration + 20.0 && t % 2.0 < 1.5 { -30.0 } else { -62.0 }
                })
                .collect();
            Ok(Some(levels))
        }));
    });
    let id = record_40_minutes(&mut rt);
    let found = wait_for_proposal(&mut rt, id);
    let Some(TrimState::Proposed { others, closing: Some(closing), .. }) = state(&mut rt, |s| s.core.trim(id)) else { panic!("a proposal set by the user's closing words") };
    assert!(closing > others + 15.0 && found > closing, "{others} {closing} {found}");
    let card = texts_in(&rt, "trim-proposal").join(" ");
    assert!(card.contains(&format!("les autres se taisent à {} et tu conclus jusqu'à {}", said(others), said(closing))), "{card}");
    assert!(!card.contains("le son du Mac se tait"), "{card}");
}

#[test]
fn the_handle_label_at_the_very_end_stays_on_the_timeline() {
    let mut rt = app_with(&FakeTrash::new());
    let id = record_40_minutes(&mut rt);
    wait_for_proposal(&mut rt, id);
    let duration = state(&mut rt, |s| s.core.recording(id).expect("the recording").duration);
    rt.update(move |s, _| s.move_trim_end(id, duration));
    settle(&mut rt);
    let band = rect(&rt, "tl-area");
    let label = rect(&rt, "trim-label");
    let (handle, _) = on_screen(&rt, "trim-handle");
    assert!(label[0] + label[2] <= band[0] + band[2] + 0.5, "the label {label:?} spills past the band {band:?}");
    assert!(label[0] + label[2] <= handle + 2.0, "left of the handle at the band's right edge: {label:?}, handle at {handle}");
    // Elsewhere it stands about the handle.
    rt.update(move |s, _| s.move_trim_end(id, duration / 2.0));
    settle(&mut rt);
    let label = rect(&rt, "trim-label");
    let (handle, _) = on_screen(&rt, "trim-handle");
    assert!((label[0] + label[2] / 2.0 - handle).abs() < 1.0, "centred on the handle: {label:?}, handle at {handle}");
}

#[test]
fn a_proposal_while_greffier_is_not_in_front_is_notified_and_shown_in_the_menu_bar() {
    // Stopped from the shortcut or the menu bar, the window closed: processing waits for an
    // answer nobody sees without a notification.
    let mut rt = app_with(&FakeTrash::new());
    let notifications = FakeNotifications::new(greffier_core::adapters::PermissionState::Granted);
    let fake = notifications.clone();
    rt.update(move |s, _| s.notifications = Some(Box::new(fake)));
    let id = record_40_minutes(&mut rt);
    assert!(notifications.posted().is_empty(), "nothing yet during the search");
    let found = wait_for_proposal(&mut rt, id);
    let folder = state(&mut rt, |s| s.core.recording(id).expect("the recording").folder_name.clone());
    let expected = rune_notify::Notification::new(format!("trim:{folder}"), format!("Fin de réunion détectée à {}", said(found)))
        .body("Ouvre Greffier pour recadrer ou tout garder : le traitement attend ta réponse.")
        .info("folder", folder.clone());
    assert_eq!(notifications.posted(), [expected]);
    assert_eq!(state(&mut rt, |s| s.menu_bar_state()), greffier_menubar::State::Ready { possible: true, waiting: 1 });
    // The answer given, the menu bar has nothing waiting any more.
    tap(&mut rt, "trim-decline");
    assert_eq!(state(&mut rt, |s| s.menu_bar_state()), greffier_menubar::State::Ready { possible: true, waiting: 0 });

    // Greffier in front: its window shows the card, no notification.
    let mut rt = app_with(&FakeTrash::new());
    let notifications = FakeNotifications::new(greffier_core::adapters::PermissionState::Granted);
    notifications.set_focused(true);
    let fake = notifications.clone();
    rt.update(move |s, _| s.notifications = Some(Box::new(fake)));
    let id = record_40_minutes(&mut rt);
    wait_for_proposal(&mut rt, id);
    assert!(notifications.posted().is_empty());
}

#[test]
fn with_the_end_at_the_very_end_nothing_is_offered_to_cut() {
    let mut rt = app_with(&FakeTrash::new());
    let id = record_40_minutes(&mut rt);
    wait_for_proposal(&mut rt, id);
    let duration = state(&mut rt, |s| s.core.recording(id).expect("the recording").duration);
    rt.update(move |s, _| s.move_trim_end(id, duration));
    settle(&mut rt);
    assert!(!shown(&rt, "trim-accept"), "« Recadrer » would cut nothing");
    let card = texts_in(&rt, "trim-proposal").join(" ");
    assert!(card.contains("rien ne serait coupé") && !card.contains("garde les"), "{card}");
}

#[test]
fn after_the_trim_the_player_starts_again_from_a_place_still_in_the_media() {
    // The handle dropped at the end puts the playhead there: once trimmed, that is the very end
    // of the media, so playback goes back to its start.
    let mut rt = app_with(&FakeTrash::new());
    let id = record_40_minutes(&mut rt);
    let found = wait_for_proposal(&mut rt, id);
    drag_handle(&mut rt, -50.0);
    let end = state(&mut rt, |s| s.trim_end(id).expect("an end"));
    assert!(end < found && state(&mut rt, |s| (s.pos - end).abs() < 0.5));
    tap(&mut rt, "trim-accept");
    wait(&mut rt, 1.5);
    assert_eq!(state(&mut rt, |s| s.core.trim(id)), None, "trimmed");
    assert_eq!(state(&mut rt, |s| s.pos), 0.0);

    // From earlier in the media, playback stays where it was.
    let mut rt = app_with(&FakeTrash::new());
    let id = record_40_minutes(&mut rt);
    wait_for_proposal(&mut rt, id);
    rt.update(|s, _| s.seek(600.0));
    tap(&mut rt, "trim-accept");
    wait(&mut rt, 1.5);
    assert_eq!(state(&mut rt, |s| s.core.trim(id)), None, "trimmed");
    assert_eq!(state(&mut rt, |s| s.pos), 600.0);
}

#[test]
fn the_sidebar_says_a_recording_waits_for_its_trim() {
    let mut rt = app_with(&FakeTrash::new());
    let id = record_40_minutes(&mut rt);
    wait_for_motion(&mut rt);
    assert!(texts_in(&rt, &format!("m{id}")).join(" ").contains("recherche de la fin"), "{:?}", texts_in(&rt, &format!("m{id}")));
    wait_for_proposal(&mut rt, id);
    settle(&mut rt);
    let row = texts_in(&rt, &format!("m{id}")).join(" ");
    assert!(row.contains("fin à confirmer") && !row.contains("à traiter"), "{row}");

    // No end found on request: the user places it.
    let mut rt = app_changed(&FakeTrash::new(), call_to_the_end);
    without_processing_on_stop(&mut rt);
    let id = record_40_minutes(&mut rt);
    wait(&mut rt, 2.0);
    tap(&mut rt, "trim-find");
    wait(&mut rt, 2.0);
    settle(&mut rt);
    assert_eq!(state(&mut rt, |s| s.core.trim(id)), Some(TrimState::NotFound));
    let row = texts_in(&rt, &format!("m{id}")).join(" ");
    assert!(row.contains("fin à placer") && !row.contains("fin à confirmer"), "{row}");
}

fn cmd_wheel(rt: &mut Runtime<App>, (x, y): (f32, f32), dy: f32) {
    rt.wheel_event(rune::WheelEvent::new(0.0, dy).at(x, y).mods(rune::Mods { cmd: true, ..rune::Mods::default() }));
    settle(rt);
}

/// The timeline's view: its first instant and its length.
fn view(rt: &mut Runtime<App>, id: RecordingId) -> (f64, f64) {
    state(rt, |s| s.timeline.range(s.core.recording(id).expect("the recording").duration.max(1.0)))
}

#[test]
fn zoomed_in_the_handle_follows_the_view_and_drags_by_the_instants_it_shows() {
    let mut rt = app_with(&FakeTrash::new());
    let id = record_40_minutes(&mut rt);
    let found = wait_for_proposal(&mut rt, id);
    let duration = state(&mut rt, |s| s.core.recording(id).expect("the recording").duration);

    // ⌘ + wheel over the handle zooms the timeline around it: the handle does not take the wheel.
    let (x, _) = on_screen(&rt, "trim-handle");
    let (_, y) = on_screen(&rt, "trim-lane");
    for _ in 0..6 {
        cmd_wheel(&mut rt, (x, y), 30.0);
    }
    let (start, span) = view(&mut rt, id);
    assert!(span < duration / 4.0, "zoomed in: {span} s of {duration}");

    // The handle is where the zoomed view draws the end.
    let [x0, _, width, _] = rect(&rt, "tl-area");
    let (x, y) = on_screen(&rt, "trim-handle");
    let drawn = x0 + ((found - start) / span) as f32 * width;
    assert!((x - drawn).abs() < 2.0, "handle at {x}, the end drawn at {drawn}");

    // Dragged 100 points left: the end moves by 100 points of the zoomed view; meanwhile the
    // playhead does not scrub and the view does not pan.
    let pos = state(&mut rt, |s| s.pos);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    for step in 1..=10 {
        rt.pointer_move(x - 10.0 * step as f32, y);
        rt.frame(1.0 / 60.0);
    }
    state(&mut rt, |s| assert!(!s.scrubbing && s.pos == pos, "the tracks under the handle do not scrub"));
    assert_eq!(view(&mut rt, id), (start, span), "the drag does not pan the timeline");
    rt.pointer_up(x - 100.0, y);
    settle(&mut rt);

    let moved = state(&mut rt, |s| s.trim_end(id).expect("an end"));
    let expected = found - 100.0 / f64::from(width) * span;
    assert!((moved - expected).abs() < span * 0.01, "moved to {moved}, expected about {expected}");
}

#[test]
fn the_handle_leaves_the_band_with_its_end_and_the_shade_covers_what_follows_it() {
    let mut rt = app_with(&FakeTrash::new());
    let id = record_40_minutes(&mut rt);
    let found = wait_for_proposal(&mut rt, id);
    let (x, _) = on_screen(&rt, "trim-handle");
    let (_, y) = on_screen(&rt, "trim-lane");
    for _ in 0..6 {
        cmd_wheel(&mut rt, (x, y), 30.0);
    }
    let band = rect(&rt, "tl-area");

    // Panned to later instants, past the end: all of it is to be cut.
    rt.update(move |s, _| s.pan_timeline(-100_000.0, band[2]));
    settle(&mut rt);
    assert!(view(&mut rt, id).0 > found);
    assert!(!shown(&rt, "trim-handle"), "the end is out of view");
    let shade = rect(&rt, "trim-shade");
    assert!((shade[0] - band[0]).abs() < 1.0 && (shade[2] - band[2]).abs() < 1.0, "the shade covers the band: {shade:?} over {band:?}");

    // Panned to earlier instants, before the end: all of it is kept.
    rt.update(move |s, _| s.pan_timeline(100_000.0, band[2]));
    settle(&mut rt);
    let (start, span) = view(&mut rt, id);
    assert!(start + span < found);
    assert!(!shown(&rt, "trim-handle"));
    assert!(!shown(&rt, "trim-shade"));
}

#[test]
fn after_an_import_the_now_or_later_question_waits_for_the_trim_answer() {
    let mut rt = app_with(&FakeTrash::new());
    // A 40-minute media from elsewhere, dropped on the window.
    let recorded = record_40_minutes(&mut rt);
    tap(&mut rt, "trim-decline");
    let media: PathBuf = temp_folder().join("réunion oubliée.mp4");
    std::fs::copy(state(&mut rt, |s| s.core.media_file(recorded).expect("media")), &media).expect("copy");
    rt.drop_files(vec![media], Some((SIZE.0 / 2.0, SIZE.1 / 2.0)));
    settle(&mut rt);
    wait_for_motion(&mut rt);
    tap(&mut rt, "import-ok");
    let id = state(&mut rt, |s| s.core.recordings().iter().find(|m| m.title == "réunion oubliée").expect("imported").id);

    assert!(shown(&rt, "trim-searching"));
    assert!(!shown(&rt, "import-now"), "the question waits");
    wait_for_proposal(&mut rt, id);
    assert!(!shown(&rt, "import-now"), "the question still waits");

    tap(&mut rt, "trim-decline");
    wait_for_motion(&mut rt);
    assert!(shown(&rt, "import-now"), "now the question comes");
    assert_eq!(queued(&mut rt, id), None, "an import is processed when the user says so");
}

// --- Round 2: the search that ends without an end, « Recadrer… », the end placed by hand -------

#[test]
fn when_no_end_is_found_the_card_goes_away_on_its_own() {
    let mut rt = app_changed(&FakeTrash::new(), call_to_the_end);
    let id = record_40_minutes(&mut rt);
    assert!(shown(&rt, "trim-searching"));

    // Time passes, the user does nothing.
    wait(&mut rt, 2.0);

    assert!(!shown(&rt, "trim-searching"), "the page follows the end of the search");
    assert!(shown(&rt, "stop-proc") || shown(&rt, "step0"), "the processing card is back");
    assert_eq!(queued(&mut rt, id), Some(Stage::Transcription));
}

#[test]
fn without_processing_on_stop_the_card_also_goes_away_on_its_own() {
    // Nothing is queued after the search: only the search's end tells the page to change.
    let mut rt = app_changed(&FakeTrash::new(), call_to_the_end);
    without_processing_on_stop(&mut rt);
    let id = record_40_minutes(&mut rt);
    assert!(shown(&rt, "trim-searching"));

    wait(&mut rt, 2.0);

    assert!(!shown(&rt, "trim-searching"), "the page follows the end of the search");
    assert!(shown(&rt, "process"), "« Transcrire et faire le bilan » is back");
    assert_eq!(queued(&mut rt, id), None);
}

#[test]
fn a_search_that_cannot_read_the_mac_audio_says_so() {
    let mut rt = app_changed(&FakeTrash::new(), |a| a.audio_levels = Box::new(FakeAudioLevels::new(1.5, |_| Err("Le média est illisible.".into()))));
    let id = record_40_minutes(&mut rt);
    wait(&mut rt, 2.0);
    assert!(!shown(&rt, "trim-searching"));
    state(&mut rt, |s| {
        let toast = s.toast.as_ref().expect("a toast says why");
        assert!(toast.error);
        assert!(!toast.text.contains(".)") && !toast.text.contains(".."), "{}", toast.text);
    });
    assert_eq!(queued(&mut rt, id), Some(Stage::Transcription));
}

#[test]
fn after_an_import_with_no_end_found_the_question_comes_on_its_own() {
    let mut rt = app_changed(&FakeTrash::new(), call_to_the_end);
    let recorded = record_40_minutes(&mut rt);
    wait(&mut rt, 2.0);
    let media: PathBuf = temp_folder().join("réunion entière.mp4");
    std::fs::copy(state(&mut rt, |s| s.core.media_file(recorded).expect("media")), &media).expect("copy");
    rt.drop_files(vec![media], Some((SIZE.0 / 2.0, SIZE.1 / 2.0)));
    settle(&mut rt);
    wait_for_motion(&mut rt);
    tap(&mut rt, "import-ok");
    assert!(!shown(&rt, "import-now"));

    wait(&mut rt, 2.0);
    wait_for_motion(&mut rt);

    assert!(shown(&rt, "import-now"), "the question comes without a click");
}

#[test]
fn recadrer_on_a_recording_left_to_process_looks_for_the_end_again() {
    let trash = FakeTrash::new();
    let mut rt = app_with(&trash);
    without_processing_on_stop(&mut rt);
    let id = record_40_minutes(&mut rt);
    wait_for_proposal(&mut rt, id);
    // The proposal is set aside (as when the app quits): the recording waits, whole.
    tap(&mut rt, "trim-decline");
    assert_eq!(state(&mut rt, |s| s.core.trim(id)), None);
    assert!(shown(&rt, "process"));
    wait_for_motion(&mut rt);

    tap(&mut rt, "trim-find");
    let end = wait_for_proposal(&mut rt, id);
    tap(&mut rt, "trim-accept");
    wait(&mut rt, 1.5);

    assert_eq!(trash.trashed().len(), 1);
    assert_eq!(state(&mut rt, |s| s.core.recording(id).expect("the recording").duration), end);
    assert_eq!(queued(&mut rt, id), None, "processing stays the user's");
    assert!(shown(&rt, "process"));
}

#[test]
fn recadrer_is_also_in_the_recording_s_right_click_menu() {
    let mut rt = app_with(&FakeTrash::new());
    without_processing_on_stop(&mut rt);
    let id = record_40_minutes(&mut rt);
    wait_for_proposal(&mut rt, id);
    tap(&mut rt, "trim-decline");
    secondary_tap(&mut rt, &format!("m{id}"));
    choose(&mut rt, &format!("menu{id}"), "Recadrer…");
    assert_eq!(state(&mut rt, |s| s.core.trim(id)), Some(TrimState::Analyzing));
}

#[test]
fn when_no_end_is_found_on_request_the_end_is_placed_by_hand() {
    let trash = FakeTrash::new();
    let mut rt = app_changed(&trash, call_to_the_end);
    without_processing_on_stop(&mut rt);
    let id = record_40_minutes(&mut rt);
    wait(&mut rt, 2.0);
    wait_for_motion(&mut rt);

    tap(&mut rt, "trim-find");
    wait(&mut rt, 2.0);

    assert!(shown(&rt, "trim-by-hand"));
    assert!(shown(&rt, "trim-handle"), "a handle at the end of the media");
    assert!(!shown(&rt, "trim-accept"), "nothing to trim before the end is placed");
    drag_handle(&mut rt, -200.0);
    let placed = state(&mut rt, |s| s.trim_end(id).expect("an end"));
    let duration = state(&mut rt, |s| s.core.recording(id).expect("the recording").duration);
    assert!(placed < duration - 60.0, "{placed} of {duration}");

    tap(&mut rt, "trim-accept");
    wait(&mut rt, 1.5);
    assert!((state(&mut rt, |s| s.core.recording(id).expect("the recording").duration) - placed).abs() < 0.01);
    assert_eq!(trash.trashed().len(), 1);
}

#[test]
fn the_end_moved_stays_when_the_trim_fails() {
    let mut rt = app_changed(&FakeTrash::new(), |a| a.trimmer = Box::new(FakeTrimmer::new(1.0).failing("Opération non autorisée.")));
    let id = record_40_minutes(&mut rt);
    let found = wait_for_proposal(&mut rt, id);
    drag_handle(&mut rt, -60.0);
    let moved = state(&mut rt, |s| s.trim_end(id).expect("an end"));
    assert!(moved < found);

    tap(&mut rt, "trim-accept");
    wait(&mut rt, 1.5);

    state(&mut rt, |s| {
        assert!(matches!(s.core.trim(id), Some(TrimState::Proposed { end, .. }) if end == found));
        assert_eq!(s.trim_end(id), Some(moved), "the handle stays where the user put it");
        let toast = s.toast.as_ref().expect("a toast");
        assert!(toast.error && !toast.text.contains(".."), "{}", toast.text);
    });
}

// --- Round 3: two imports, « Écouter la fin », the trim's progress -----------------------------

/// Drops `media` on the window and confirms the import; returns the new recording.
fn import_media(rt: &mut Runtime<App>, media: PathBuf) -> RecordingId {
    let before: Vec<RecordingId> = state(rt, |s| s.core.recordings().iter().map(|m| m.id).collect());
    rt.drop_files(vec![media], Some((SIZE.0 / 2.0, SIZE.1 / 2.0)));
    settle(rt);
    wait_for_motion(rt);
    tap(rt, "import-ok");
    state(rt, |s| s.core.recordings().iter().map(|m| m.id).find(|id| !before.contains(id)).expect("a new recording"))
}

#[test]
fn two_imports_whose_trims_are_pending_each_get_their_question() {
    let mut rt = app_with(&FakeTrash::new());
    let recorded = record_40_minutes(&mut rt);
    wait_for_proposal(&mut rt, recorded);
    tap(&mut rt, "trim-decline");
    let file = state(&mut rt, |s| s.core.media_file(recorded).expect("media"));
    let folder = temp_folder();
    let medias: Vec<PathBuf> = ["lundi.mp4", "mardi.mp4"].iter().map(|n| folder.join(n)).collect();
    for m in &medias {
        std::fs::copy(&file, m).expect("copy");
    }
    let first = import_media(&mut rt, medias[0].clone());
    let second = import_media(&mut rt, medias[1].clone());
    assert_eq!(state(&mut rt, |s| s.process_imported.clone()), [first, second], "both questions are kept");

    wait(&mut rt, 2.0);
    for id in [first, second] {
        rt.update(|s, _| s.decline_trim(id));
    }
    settle(&mut rt);
    assert_eq!(state(&mut rt, |s| s.process_question()), Some(first));
    wait_for_motion(&mut rt);
    tap(&mut rt, "import-later");
    assert_eq!(state(&mut rt, |s| s.process_question()), Some(second), "then the second one's");
    wait_for_motion(&mut rt);
    tap(&mut rt, "import-now");
    assert_eq!(queued(&mut rt, second), Some(Stage::Transcription));
    assert_eq!(queued(&mut rt, first), None);
}

#[test]
fn listening_to_the_end_stops_at_the_end_chosen() {
    let mut rt = app_with(&FakeTrash::new());
    let id = record_40_minutes(&mut rt);
    let end = wait_for_proposal(&mut rt, id);
    tap(&mut rt, "trim-listen");
    // Playback starts 10 s before the end and stops there, as a passage to check's clip does
    // (the headless player of a real file does not move: its stop is tested with the clips).
    state(&mut rt, |s| {
        assert!((s.pos - (end - 10.0)).abs() < 0.01, "{}", s.pos);
        assert_eq!(s.listen_until, Some(end));
    });
}

#[test]
fn the_trim_shows_its_progress() {
    let mut rt = app_changed(&FakeTrash::new(), |a| a.trimmer = Box::new(FakeTrimmer::new(3.0)));
    let id = record_40_minutes(&mut rt);
    wait_for_proposal(&mut rt, id);
    tap(&mut rt, "trim-accept");
    wait(&mut rt, 1.5);
    assert!(shown(&rt, "trim-running"));
    assert!(shown(&rt, "trim-progress"));
    let progress = state(&mut rt, |s| s.core.trim_progress(id)).expect("a progress");
    assert!(progress > 0.2 && progress < 0.8, "{progress}");
}
