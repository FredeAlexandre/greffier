//! Recording a meeting: the button, ⇧⌘R, markers, a false start offered for deletion, and
//! processing on stop (cycle 1 QA, B1, B2, B4, B5, B9). The prototype's capture runs 20 times
//! faster than the clock and lasts at least a minute; a real-time capture makes short recordings.

mod support;

use greffier::{App, Page};
use greffier_core::fake::{FakeCapture, FakeTrash};
use greffier_core::{Greffier, MeetingId, Stage, Status, demo};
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
    assert!((200.0..=360.0).contains(&w), "a modest size: {w} wide");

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
