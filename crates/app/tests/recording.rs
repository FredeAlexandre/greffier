//! Recording a meeting: the button, ⇧⌘R, markers, a false start offered for deletion, and
//! processing on stop (cycle 1 QA, B1, B2, B4, B5, B9). The prototype's capture runs 20 times
//! faster than the clock and lasts at least a minute; a real-time capture makes short recordings.

mod support;

use greffier::{App, Page};
use greffier_core::fake::{FakeCapture, FakeTrash};
use greffier_core::{Greffier, MeetingId, Stage, Status, demo};
use greffier_menubar::{AppChoice, AppLine, app_menu};
use rune::Runtime;
use support::*;

/// The meeting the last recording made: the most recent one.
fn last_recorded(rt: &mut Runtime<App>) -> MeetingId {
    state(rt, |s| s.core.meetings()[0].id)
}

#[test]
fn the_record_button_records_while_time_passes_and_the_meeting_opens_at_stop() {
    let mut rt = app_on(demo_core());
    let before = state(&mut rt, |s| s.core.meetings().len());

    tap(&mut rt, "record");
    state(&mut rt, |s| {
        assert!(s.page == Page::Recording);
        let r = s.core.recording().expect("recording");
        assert_eq!(r.sources, s.core.settings().sources, "the sources of the settings are recorded");
    });
    wait(&mut rt, 0.5);
    let early = state(&mut rt, |s| s.core.recording().expect("recording").duration);
    wait(&mut rt, 0.5);
    let recorded = state(&mut rt, |s| s.core.recording().expect("recording").duration);
    assert!(early > 0.0 && recorded > early, "the duration runs: {early} then {recorded}");
    tap(&mut rt, "stop");

    let id = last_recorded(&mut rt);
    state(&mut rt, |s| {
        assert!(s.core.recording().is_none());
        assert_eq!(s.core.meetings().len(), before + 1);
        assert!(s.core.meeting(id).expect("the new meeting").duration >= recorded);
        assert!(s.page == Page::Meeting(id), "the new meeting opens");
    });
    assert!(shown(&rt, &format!("m{id}")), "it is in the sidebar");
}

#[test]
fn during_a_recording_the_sidebar_button_brings_its_page_back_then_stops_it() {
    let mut rt = app_on(demo_core());
    tap(&mut rt, "record");
    tap(&mut rt, "nav-home");

    tap(&mut rt, "record");
    state(&mut rt, |s| {
        assert!(s.page == Page::Recording);
        assert!(s.core.recording().is_some(), "away from its page, the button only shows the recording");
    });
    tap(&mut rt, "record");
    assert!(state(&mut rt, |s| s.core.recording().is_none()), "on its page, the button stops it");
}

#[test]
fn shift_command_r_starts_and_stops_the_recording_when_the_global_shortcut_is_not_registered() {
    let mut rt = app_on(demo_core());
    let before = state(&mut rt, |s| s.core.meetings().len());

    press(&mut rt, shift_cmd('r'));
    assert!(state(&mut rt, |s| s.core.recording().is_some()));
    wait(&mut rt, 0.5);
    press(&mut rt, shift_cmd('r'));

    state(&mut rt, |s| {
        assert!(s.core.recording().is_none());
        assert_eq!(s.core.meetings().len(), before + 1);
    });
}

#[test]
fn markers_placed_with_the_button_and_command_m_reach_the_meeting() {
    let mut rt = app_on(demo_core());
    tap(&mut rt, "record");
    wait(&mut rt, 0.5);

    tap(&mut rt, "marker");
    wait(&mut rt, 0.5);
    press(&mut rt, cmd('m'));
    let placed = state(&mut rt, |s| s.core.recording().expect("recording").markers.clone());
    assert_eq!(placed.len(), 2, "one marker per gesture: {placed:?}");
    tap(&mut rt, "stop");

    let id = last_recorded(&mut rt);
    let kept: Vec<f64> = state(&mut rt, |s| s.core.meeting(id).expect("the meeting").markers.iter().map(|m| m.instant).collect());
    assert_eq!(kept.len(), placed.len());
    for (k, p) in kept.iter().zip(&placed) {
        assert!((k - p).abs() < 0.01, "kept at {k}, placed at {p}");
    }
}

/// A capture in real time with no minimum duration, and this trash: a recording stopped within
/// seconds is a false start.
fn real_time_recording(trash: &FakeTrash) -> Runtime<App> {
    let trash = trash.clone();
    app_on(Greffier::with_meetings(
        temp_folder(),
        adapters_with(|a| {
            a.capture = Box::new(FakeCapture::new(1.0, 0.0));
            a.trash = Box::new(trash);
        }),
        demo::meetings(),
    ))
}

#[test]
fn a_recording_under_a_minute_is_offered_for_deletion_and_deleting_trashes_it() {
    let trash = FakeTrash::new();
    let mut rt = real_time_recording(&trash);
    tap(&mut rt, "record");
    wait(&mut rt, 2.0);
    tap(&mut rt, "stop");

    let id = last_recorded(&mut rt);
    let folder = state(&mut rt, |s| {
        assert_eq!(s.short_recordings, [id], "the question is asked about it");
        assert_eq!(s.core.meeting(id).expect("the meeting").status, Status::ToProcess, "not processed before the answer");
        s.core.meeting_folder(id).expect("its folder")
    });
    wait_for_motion(&mut rt);
    tap(&mut rt, "short-delete");

    assert_eq!(trash.trashed(), [folder]);
    state(&mut rt, |s| {
        assert!(s.short_recordings.is_empty());
        assert!(s.core.meeting(id).is_none());
        assert!(s.page == Page::Overview);
    });
    assert!(!shown(&rt, &format!("m{id}")));
}

#[test]
fn a_short_recording_kept_is_processed_like_any_other() {
    let trash = FakeTrash::new();
    let mut rt = real_time_recording(&trash);
    tap(&mut rt, "record");
    wait(&mut rt, 2.0);
    tap(&mut rt, "stop");
    let id = last_recorded(&mut rt);
    wait_for_motion(&mut rt);

    tap(&mut rt, "short-keep");

    assert!(trash.trashed().is_empty());
    state(&mut rt, |s| {
        assert!(s.short_recordings.is_empty());
        assert_eq!(queued_at(&s.core.meeting(id).expect("kept").status), Some(Stage::Transcription), "processing on stop is on");
    });
}

#[test]
fn with_processing_on_stop_turned_off_the_meeting_waits_for_its_process_button() {
    let mut rt = app_on(demo_core());
    tap(&mut rt, "record");
    wait_for_motion(&mut rt);
    tap(&mut rt, "process-on-stop");
    assert!(!state(&mut rt, |s| s.core.settings().process_on_stop));
    wait(&mut rt, 0.5);
    tap(&mut rt, "stop");

    let id = last_recorded(&mut rt);
    assert_eq!(state(&mut rt, |s| s.core.meeting(id).expect("the meeting").status.clone()), Status::ToProcess);
    wait_for_motion(&mut rt);
    tap(&mut rt, "process");

    assert_eq!(state(&mut rt, |s| queued_at(&s.core.meeting(id).expect("the meeting").status)), Some(Stage::Transcription));
}

/// How many pictures the preview has been given so far.
fn pictures(rt: &mut Runtime<App>) -> u64 {
    state(rt, |s| s.preview.pixels.signature().1)
}

#[test]
fn the_recording_page_shows_the_recorded_screen_a_few_times_a_second() {
    let mut rt = app_on(demo_core());
    tap(&mut rt, "record");
    wait(&mut rt, 0.1);
    assert!(shown(&rt, "rec-preview"), "the preview is on the recording page");
    state(&mut rt, |s| {
        assert!(s.preview.sequence > 0, "a picture from the start");
        assert_eq!(s.preview.size, Some(greffier_core::fake::DEMO_SCREEN));
        assert_eq!(s.preview.pixels.size(), greffier_core::fake::DEMO_SCREEN);
    });
    // Inside the recording card, at the picture's aspect ratio.
    let [cx, cy, cw, ch] = rect(&rt, "rec-card");
    let [x, y, w, h] = rect(&rt, "rec-preview");
    assert!(x >= cx && y >= cy && x + w <= cx + cw && y + h <= cy + ch, "the preview {:?} is in the card {:?}", [x, y, w, h], [cx, cy, cw, ch]);
    assert!((w / h - 480.0 / 300.0).abs() < 0.02, "{w}×{h}");
    assert!((210.0..=360.0).contains(&w), "a modest size: {w} wide");

    // About five pictures a second, each one new: no picture is given twice.
    let before = pictures(&mut rt);
    let sequence = state(&mut rt, |s| s.preview.sequence);
    wait(&mut rt, 2.0);
    let given = pictures(&mut rt) - before;
    assert!((8..=11).contains(&given), "{given} pictures in 2 s");
    assert!(state(&mut rt, |s| s.preview.sequence) > sequence);

    // Away from its page, no picture is converted.
    tap(&mut rt, "nav-home");
    let away = pictures(&mut rt);
    wait(&mut rt, 1.0);
    assert_eq!(pictures(&mut rt), away, "no pictures while the page is not shown");
    tap(&mut rt, "record");
    wait(&mut rt, 0.3);
    assert!(pictures(&mut rt) > away, "back on the page, the pictures come again");

    // Stopped: the next recording starts with no picture of this one.
    tap(&mut rt, "stop");
    wait(&mut rt, 0.1);
    state(&mut rt, |s| assert_eq!((s.preview.sequence, s.preview.size), (0, None)));
}

#[test]
fn without_the_screen_source_the_recording_page_has_no_preview() {
    let mut rt = app_on(demo_core());
    rt.update(|s, _| s.toggle_source(0));
    tap(&mut rt, "record");
    wait(&mut rt, 1.0);
    assert!(state(&mut rt, |s| s.core.recording().is_some_and(|r| !r.sources.screen)));
    assert!(shown(&rt, "rec-card"));
    assert!(!shown(&rt, "rec-preview"), "no preview without the screen");
    assert_eq!(pictures(&mut rt), 0);
}

/// Whether two rects ([x, y, w, h]) share any area.
fn overlap(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
}

#[test]
fn the_preview_never_covers_the_recording_card_from_the_smallest_window_up() {
    // The window's minimum size, the VM's opening size, the default, a wide screen.
    for size in [(980.0, 640.0), (1024.0, 678.0), (1360.0, 860.0), (1920.0, 1080.0)] {
        let mut rt = app_sized(demo_core(), size);
        rt.update(|s, _| s.start_recording());
        wait(&mut rt, 0.3);
        let card = rect(&rt, "rec-card");
        let preview = rect(&rt, "rec-preview-card");
        let inside = |r: [f32; 4]| r[0] >= card[0] - 0.5 && r[0] + r[2] <= card[0] + card[2] + 0.5 && r[1] >= card[1] - 0.5 && r[1] + r[3] <= card[1] + card[3] + 0.5;
        assert!(inside(preview), "{size:?}: the preview {preview:?} is out of the card {card:?}");
        let status = rect(&rt, "rec-status");
        assert!(!overlap(status, preview), "{size:?}: the preview {preview:?} covers the status {status:?}");
        // The status column holds its content: nothing of it runs out under the preview.
        for key in ["rec-status", "lvl-mic", "lvl-sys", "rec-timer", "stop", "marker"] {
            let r = rect(&rt, key);
            assert!(inside(r), "{size:?}: {key} {r:?} is out of the card {card:?}");
            assert!(r[0] + r[2] <= status[0] + status[2] + 0.5, "{size:?}: {key} {r:?} runs out of the status {status:?}");
            assert!(!overlap(r, preview), "{size:?}: the preview {preview:?} covers {key} {r:?}");
        }
        // Beside the status, never under it: the card stays compact.
        let status = rect(&rt, "rec-status");
        assert!(preview[0] >= status[0] + status[2] && preview[1] < status[1] + status[3], "{size:?}: the preview {preview:?} is not beside the status {status:?}");
        let [_, _, w, _] = rect(&rt, "rec-preview");
        assert!((210.0..=360.0).contains(&w), "{size:?}: the preview is {w} wide");
        // No empty band between the status and the preview, however wide the window: the meters'
        // bars run to the status's edge (one bar's pitch at most short of it), lined up in both
        // meters, and the preview starts one gutter (24 pt) further.
        let edge = status[0] + status[2];
        assert!(preview[0] - edge <= 24.5, "{size:?}: {} pt between the status {status:?} and the preview {preview:?}", preview[0] - edge);
        let ends: Vec<f32> = ["lvl-mic", "lvl-sys"].map(|key| last_bar_end(&rt, key)).into();
        for (key, end) in ["lvl-mic", "lvl-sys"].iter().zip(&ends) {
            assert!(edge - end <= 8.0 && *end <= edge + 0.5, "{size:?}: {key}'s bars end at {end}, the status at {edge}: an empty band before the preview");
        }
        assert!((ends[0] - ends[1]).abs() < 0.5 && (rect(&rt, "lvl-mic")[0] - rect(&rt, "lvl-sys")[0]).abs() < 0.5, "{size:?}: the two meters' bars are not lined up");
    }
}

/// Where the last bar of the meter keyed `key` ends, on the x axis.
fn last_bar_end(rt: &Runtime<App>, key: &str) -> f32 {
    let inside = format!("/{key}/");
    rt.elements().into_iter().filter(|e| !e.exiting && e.path.contains(&inside)).map(|e| e.rect[0] + e.rect[2]).fold(f32::MIN, f32::max)
}

/// #48: ⌘Q, the Dock's Quit or a quit Apple event during a recording would cut it off. macOS asks
/// the app first, and the answer reads what the app tells it of the recording, at once.
#[test]
fn quitting_is_refused_during_a_recording_and_the_app_says_why() {
    let mut rt = app_on(demo_core());
    let recording = state(&mut rt, |s| s.recording_now.clone());
    assert!(!recording.load(std::sync::atomic::Ordering::Acquire));
    let toast = |rt: &mut Runtime<App>| state(rt, |s| s.toast.as_ref().map(|t| t.text.clone()));

    tap(&mut rt, "record");
    assert!(recording.load(std::sync::atomic::Ordering::Acquire), "macOS's question finds the recording running");
    // ⌘Q: the application menu's Quit stays active, or AppKit would swallow the key unanswered.
    let quit_active = state(&mut rt, |s| {
        app_menu(s.menu_bar_state()).into_iter().any(|l| matches!(l, AppLine::Choice { choice: AppChoice::Quit, active: true, .. }))
    });
    assert!(quit_active, "⌘Q reaches Greffier during a recording");
    rt.update(|s, _| s.choose_in_app_menu(AppChoice::Quit));
    settle(&mut rt);
    assert_eq!(toast(&mut rt).as_deref(), Some("Arrête l'enregistrement avant de quitter Greffier."), "a toast says to stop the recording first");
    assert!(state(&mut rt, |s| s.recorded()), "the recording goes on");

    wait_for_motion(&mut rt);
    tap(&mut rt, "stop");
    assert!(!recording.load(std::sync::atomic::Ordering::Acquire), "stopped, Greffier quits again");
    rt.update(|s, _| s.toast = None);
    rt.update(|s, _| s.choose_in_app_menu(AppChoice::Quit));
    settle(&mut rt);
    assert_eq!(toast(&mut rt), None, "nothing to refuse");
}

/// #48: a logout, restart or shutdown isn't held up by a recording: the app stops it as it quits,
/// so the meeting is kept whole instead of left « en cours ».
#[test]
fn quitting_with_the_session_stops_the_recording_and_keeps_the_meeting() {
    let mut rt = app_on(demo_core());
    let before = state(&mut rt, |s| s.core.meetings().len());
    tap(&mut rt, "record");
    wait(&mut rt, 0.5);

    rt.update(|s, _| s.quitting());

    state(&mut rt, |s| {
        assert!(s.core.recording().is_none(), "the recording stopped");
        assert_eq!(s.core.meetings().len(), before + 1, "its meeting is kept");
    });
}
