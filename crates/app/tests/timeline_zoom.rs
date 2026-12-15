//! Zooming and panning the timeline (issue #44): ⌘ + wheel and pinch zoom around the pointer,
//! a horizontal swipe or Shift + wheel pans once zoomed, playback pages the view along, ⌘0 and
//! a double click on the ruler show the whole recording again. A plain wheel keeps scrolling the
//! page.

mod support;

use greffier::viewport::{label_lead, label_width};
use greffier::{App, Viewport};
use greffier_core::{Recording, Status};
use rune::{MagnifyEvent, Mods, Runtime, WheelEvent};
use support::*;

fn open_recording(rt: &mut Runtime<App>) -> Recording {
    let id = state(rt, |s| s.core.recordings().iter().filter(|m| m.status == Status::Done).max_by(|a, b| a.duration.total_cmp(&b.duration)).expect("a processed recording").id);
    tap(rt, &format!("m{id}"));
    wait(rt, 0.5);
    state(rt, |s| s.recording().expect("its page").clone())
}

/// The band where instants are drawn: its left edge and width, in window points.
fn band(rt: &Runtime<App>) -> (f32, f32) {
    let r = rect(rt, "tl-area");
    (r[0], r[2])
}

/// A point over the speakers' tracks, `f` of the way along the band.
fn over_tracks(rt: &Runtime<App>, f: f32) -> (f32, f32) {
    let (x0, w) = band(rt);
    let (_, y) = on_screen(rt, "lane0");
    (x0 + f * w, y)
}

fn cmd_wheel(rt: &mut Runtime<App>, (x, y): (f32, f32), dy: f32) {
    rt.wheel_event(WheelEvent::new(0.0, dy).at(x, y).mods(Mods { cmd: true, ..Mods::default() }));
    settle(rt);
}

/// The instant drawn at window point `x`.
fn instant_at(rt: &mut Runtime<App>, x: f32) -> f64 {
    let (x0, w) = band(rt);
    state(rt, |s| s.timeline.time(x - x0, s.recording().unwrap().duration.max(1.0), w))
}

fn view(rt: &mut Runtime<App>) -> (f64, f64) {
    state(rt, |s| s.timeline.range(s.recording().unwrap().duration.max(1.0)))
}

#[test]
fn command_wheel_zooms_in_around_the_pointer() {
    let mut rt = app_on(demo_core());
    let m = open_recording(&mut rt);
    let at = over_tracks(&rt, 0.3);
    let under = instant_at(&mut rt, at.0);

    for _ in 0..6 {
        cmd_wheel(&mut rt, at, 30.0);
    }

    let (_, span) = view(&mut rt);
    assert!(span < m.duration / 4.0, "zoomed in: {span} s shown of {}", m.duration);
    let now = instant_at(&mut rt, at.0);
    assert!((now - under).abs() < 1.0, "the instant under the pointer stays there: {now} instead of {under}");
}

#[test]
fn a_pinch_zooms_and_command_wheel_back_shows_the_whole_recording_at_most() {
    let mut rt = app_on(demo_core());
    let m = open_recording(&mut rt);
    let at = over_tracks(&rt, 0.6);

    rt.magnify_event(MagnifyEvent::new(1.0).at(at.0, at.1));
    settle(&mut rt);
    let (_, span) = view(&mut rt);
    assert!((span - m.duration / 2.0).abs() < 1.0, "a pinch of +1 doubles the zoom: {span}");

    for _ in 0..40 {
        cmd_wheel(&mut rt, at, -30.0);
    }
    assert!(state(&mut rt, |s| !s.timeline_zoomed()), "zoomed out to the whole recording, no further");
}

#[test]
fn zoomed_in_a_click_on_the_tracks_seeks_to_the_instant_under_the_pointer() {
    let mut rt = app_on(demo_core());
    open_recording(&mut rt);
    let at = over_tracks(&rt, 0.5);
    for _ in 0..40 {
        cmd_wheel(&mut rt, at, 30.0);
    }
    let (start, span) = view(&mut rt);
    assert!(span <= 6.0, "fully zoomed in: {span} s");

    let (x0, w) = band(&rt);
    let x = x0 + 0.25 * w;
    click_at(&mut rt, x, at.1);

    let pos = state(&mut rt, |s| s.pos);
    let expected = start + 0.25 * span;
    assert!((pos - expected).abs() < 0.05, "seeked to {pos} instead of {expected}");
}

#[test]
fn the_decisions_and_topics_out_of_view_are_not_drawn() {
    let mut rt = app_on(demo_core());
    let m = open_recording(&mut rt);
    let at = over_tracks(&rt, 0.0);
    for _ in 0..40 {
        cmd_wheel(&mut rt, at, 30.0);
    }
    let (start, span) = view(&mut rt);
    for (i, d) in m.decisions.iter().enumerate() {
        let inside = (start..=start + span).contains(&d.instant);
        assert_eq!(shown(&rt, &format!("dec{i}")), inside, "decision {i} at {}", d.instant);
    }
    assert!(shown(&rt, "ch0"), "the first topic, under the view");
    assert!(!shown(&rt, &format!("ch{}", m.topics.len() - 1)), "the last topic, far out of view");
}

#[test]
fn zoomed_in_a_horizontal_swipe_or_shift_wheel_pans_and_a_plain_wheel_scrolls_the_page() {
    let mut rt = app_on(demo_core());
    open_recording(&mut rt);
    let at = over_tracks(&rt, 0.5);
    for _ in 0..10 {
        cmd_wheel(&mut rt, at, 30.0);
    }
    let (start, _) = view(&mut rt);

    rt.wheel_event(WheelEvent::new(-60.0, 0.0).at(at.0, at.1).phase(rune::GesturePhase::Began));
    rt.wheel_event(WheelEvent::new(0.0, 0.0).at(at.0, at.1).phase(rune::GesturePhase::Ended));
    settle(&mut rt);
    let (after_swipe, _) = view(&mut rt);
    assert!(after_swipe > start, "a swipe to the left shows later instants: {after_swipe} after {start}");

    rt.wheel_event(WheelEvent::new(0.0, 40.0).at(at.0, at.1).mods(Mods { shift: true, ..Mods::default() }).precise(false));
    settle(&mut rt);
    let (after_shift, _) = view(&mut rt);
    assert!(after_shift < after_swipe, "Shift + wheel pans back: {after_shift} after {after_swipe}");

    // A moment later (a new turn of the wheel, as Shift is let go):
    wait(&mut rt, 0.3);
    let y_before = rect(&rt, "timeline")[1];
    rt.set_wheel_glide(false);
    rt.wheel_event(WheelEvent::new(0.0, -120.0).at(at.0, at.1).precise(false));
    settle(&mut rt);
    assert!(rect(&rt, "timeline")[1] < y_before, "a plain wheel over the zoomed timeline scrolls the page");
    assert_eq!(view(&mut rt).0, after_shift, "and leaves the timeline's view alone");
}

#[test]
fn not_zoomed_a_plain_wheel_over_the_timeline_scrolls_the_page_and_a_swipe_does_nothing() {
    let mut rt = app_on(demo_core());
    open_recording(&mut rt);
    let at = over_tracks(&rt, 0.5);
    rt.wheel_event(WheelEvent::new(-60.0, 0.0).at(at.0, at.1));
    settle(&mut rt);
    assert_eq!(state(&mut rt, |s| s.timeline), Viewport::FULL, "nothing to pan");
    wait(&mut rt, 0.3);
    let y_before = rect(&rt, "timeline")[1];

    rt.set_wheel_glide(false);
    rt.wheel_event(WheelEvent::new(0.0, -120.0).at(at.0, at.1).precise(false));
    settle(&mut rt);

    assert!(rect(&rt, "timeline")[1] < y_before, "the page scrolled");
    assert_eq!(state(&mut rt, |s| s.timeline), Viewport::FULL);
}

#[test]
fn command_zero_and_a_double_click_on_the_ruler_show_the_whole_recording_again() {
    let mut rt = app_on(demo_core());
    open_recording(&mut rt);
    let at = over_tracks(&rt, 0.5);
    for _ in 0..10 {
        cmd_wheel(&mut rt, at, 30.0);
    }
    assert!(state(&mut rt, |s| s.timeline_zoomed()));

    press(&mut rt, cmd('0'));
    assert!(!state(&mut rt, |s| s.timeline_zoomed()), "⌘0");

    for _ in 0..10 {
        cmd_wheel(&mut rt, at, 30.0);
    }
    let r = rect(&rt, "tl-ruler");
    let (x, y) = (band(&rt).0 + 5.0, r[1] + r[3] / 2.0);
    click_at(&mut rt, x, y);
    click_at(&mut rt, x, y);
    assert!(!state(&mut rt, |s| s.timeline_zoomed()), "double click on the ruler");
}

#[test]
fn playback_pages_the_zoomed_timeline_along() {
    let mut rt = app_on(demo_core());
    open_recording(&mut rt);
    let at = over_tracks(&rt, 0.0);
    for _ in 0..40 {
        cmd_wheel(&mut rt, at, 30.0);
    }
    let (start, span) = view(&mut rt);
    // From just before the view's end, playback crosses it within the wait.
    rt.update(|s, _| s.seek(start + span - 0.5));
    assert_eq!(view(&mut rt).0, start, "the instant is in view: no move");

    press(&mut rt, key(' '));
    wait(&mut rt, 1.5);

    let pos = state(&mut rt, |s| s.pos);
    let (now, _) = view(&mut rt);
    assert!(now > start && (now..=now + span).contains(&pos), "the view paged to the playhead at {pos}: {now} + {span}");
}

#[test]
fn a_seek_out_of_view_brings_it_into_view() {
    let mut rt = app_on(demo_core());
    let m = open_recording(&mut rt);
    let at = over_tracks(&rt, 0.0);
    for _ in 0..20 {
        cmd_wheel(&mut rt, at, 30.0);
    }
    let i = m.decisions.len() - 1;
    let target = m.decisions[i].instant;
    assert!(!state(&mut rt, |s| s.timeline.contains(target, m.duration.max(1.0))));

    rt.update(|s, _| s.seek(target));
    settle(&mut rt);

    assert!(state(&mut rt, |s| s.timeline.contains(target, m.duration.max(1.0))));
    assert!(shown(&rt, &format!("dec{i}")));
}

#[test]
fn another_recording_opens_on_its_whole_timeline() {
    let mut rt = app_on(demo_core());
    let m = open_recording(&mut rt);
    let at = over_tracks(&rt, 0.5);
    for _ in 0..10 {
        cmd_wheel(&mut rt, at, 30.0);
    }
    let other = state(&mut rt, |s| s.core.recordings().iter().find(|o| o.id != m.id && o.status == Status::Done).expect("another recording").id);

    tap(&mut rt, &format!("m{other}"));

    assert_eq!(state(&mut rt, |s| s.timeline), Viewport::FULL);
}

#[test]
fn a_recording_shorter_than_a_few_seconds_does_not_zoom() {
    let mut short = greffier_core::demo::recordings().into_iter().find(|m| m.status == Status::Done).expect("a recording");
    short.duration = 3.0;
    short.utterances.retain(|u| u.end <= 3.0);
    short.topics.retain(|t| t.start <= 3.0);
    short.decisions.clear();
    short.markers.clear();
    let mut rt = app_on(core_with(vec![short]));
    let id = state(&mut rt, |s| s.core.recordings()[0].id);
    tap(&mut rt, &format!("m{id}"));
    wait(&mut rt, 0.5);
    let at = over_tracks(&rt, 0.5);

    cmd_wheel(&mut rt, at, 30.0);
    rt.magnify_event(MagnifyEvent::new(1.0).at(at.0, at.1));
    settle(&mut rt);

    assert!(!state(&mut rt, |s| s.timeline_zoomed()));
    let (x0, w) = band(&rt);
    click_at(&mut rt, x0 + w / 2.0, at.1);
    let pos = state(&mut rt, |s| s.pos);
    assert!((pos - 1.5).abs() < 0.05, "a click mid-band still seeks mid-recording: {pos}");
}

#[test]
fn starting_playback_with_the_playhead_out_of_view_brings_it_into_view_and_follows_it() {
    let mut rt = app_on(demo_core());
    let m = open_recording(&mut rt);
    let t = m.duration / 2.0;
    rt.update(|s, _| s.seek(t));
    // Zoomed far in around the start, the playhead far out of view.
    let at = over_tracks(&rt, 0.0);
    for _ in 0..40 {
        cmd_wheel(&mut rt, at, 30.0);
    }
    assert!(!state(&mut rt, |s| s.timeline.contains(t, m.duration.max(1.0))));
    assert!(!shown(&rt, "playhead"));

    press(&mut rt, key(' '));
    settle(&mut rt);
    let pos = state(&mut rt, |s| s.pos);
    assert!(state(&mut rt, |s| s.timeline.contains(pos, m.duration.max(1.0))), "in view as playback starts");
    assert!(shown(&rt, "playhead"));

    // And followed: the view is only a few seconds long.
    wait(&mut rt, 7.0);
    let pos = state(&mut rt, |s| s.pos);
    assert!(pos > t + 6.0, "playing: {pos}");
    assert!(state(&mut rt, |s| s.timeline.contains(pos, m.duration.max(1.0))), "still in view at {pos}: {:?}", view(&mut rt));
    assert!(shown(&rt, "playhead"));
}

#[test]
fn a_swipe_taken_as_a_pan_keeps_panning_as_it_drifts_diagonal() {
    let mut rt = app_on(demo_core());
    open_recording(&mut rt);
    let at = over_tracks(&rt, 0.5);
    for _ in 0..10 {
        cmd_wheel(&mut rt, at, 30.0);
    }
    let (start, span) = view(&mut rt);
    let (_, w) = band(&rt);

    rt.wheel_event(WheelEvent::new(-40.0, -5.0).at(at.0, at.1).phase(rune::GesturePhase::Began));
    for _ in 0..5 {
        rt.wheel_event(WheelEvent::new(-20.0, -30.0).at(at.0, at.1));
        rt.frame(0.0);
    }
    rt.wheel_event(WheelEvent::new(0.0, 0.0).at(at.0, at.1).phase(rune::GesturePhase::Ended));
    settle(&mut rt);

    let (now, _) = view(&mut rt);
    let expected = start + f64::from(140.0 / w) * span;
    assert!((now - expected).abs() < 1e-3 * span, "panned by every horizontal part: {now} instead of {expected}");
}

#[test]
fn command_wheel_over_the_speakers_names_zooms_around_the_playhead() {
    let mut rt = app_on(demo_core());
    let m = open_recording(&mut rt);
    let t = m.duration * 0.4;
    rt.update(|s, _| s.seek(t));
    let (x0, w) = band(&rt);
    let names = (x0 - 60.0, over_tracks(&rt, 0.0).1);
    let before = state(&mut rt, |s| s.timeline.x(t, s.recording().unwrap().duration.max(1.0), w));

    for _ in 0..10 {
        cmd_wheel(&mut rt, names, 30.0);
    }

    assert!(state(&mut rt, |s| s.timeline_zoomed()));
    let after = state(&mut rt, |s| s.timeline.x(t, s.recording().unwrap().duration.max(1.0), w));
    assert!((after - before).abs() < 1.0, "the playhead held still: at {after} instead of {before}");
    assert!(shown(&rt, "playhead"));
}

#[test]
fn zoomed_in_on_a_fifty_minute_recording_the_ruler_keeps_at_least_three_labels_on_the_band() {
    let mut rt = app_on(demo_core());
    // The QA's case: 14 small steps of ⌘ + wheel, a third of the way along the band, left one
    // label across twelve minutes.
    let id = state(&mut rt, |s| s.core.recordings().iter().find(|m| m.status == Status::Done && (m.duration - 3000.0).abs() < 60.0).expect("a 50-minute recording").id);
    tap(&mut rt, &format!("m{id}"));
    wait(&mut rt, 0.5);
    let at = over_tracks(&rt, 0.37);
    for _ in 0..14 {
        cmd_wheel(&mut rt, at, 10.0);
    }
    assert!(state(&mut rt, |s| s.timeline_zoomed()));

    let (x0, w) = band(&rt);
    let labels: Vec<f32> = ruler_labels(&rt).iter().map(|r| r[0] + r[2] / 2.0).collect();
    assert!(labels.len() >= 3, "{} labels: {labels:?}", labels.len());
    // Each label stands about its tick (`label_lead`), its middle well inside the band.
    assert!(labels.iter().all(|&x| x > x0 + 10.0 && x < x0 + w - 10.0), "{labels:?} in {x0} + {w}");
}

/// A trackpad swipe at `at`: its deltas, from fingers down to fingers up, a frame apart.
fn swipe(rt: &mut Runtime<App>, at: (f32, f32), deltas: &[(f32, f32)]) {
    for (i, &(dx, dy)) in deltas.iter().enumerate() {
        let ev = WheelEvent::new(dx, dy).at(at.0, at.1);
        rt.wheel_event(if i == 0 { ev.phase(rune::GesturePhase::Began) } else { ev });
        rt.frame(0.0);
    }
    rt.wheel_event(WheelEvent::new(0.0, 0.0).at(at.0, at.1).phase(rune::GesturePhase::Ended));
    settle(rt);
}

#[test]
fn zoomed_in_a_slow_horizontal_swipe_pans() {
    let mut rt = app_on(demo_core());
    open_recording(&mut rt);
    let at = over_tracks(&rt, 0.5);
    for _ in 0..10 {
        cmd_wheel(&mut rt, at, 30.0);
    }
    let (start, span) = view(&mut rt);
    let (_, w) = band(&rt);
    let y_before = rect(&rt, "timeline")[1];

    // A point or two at a time, from the start: how a deliberate pan begins on a trackpad.
    let mut deltas = vec![(-1.0, 0.0); 30];
    deltas.extend([(-2.0, 0.0); 30]);
    swipe(&mut rt, at, &deltas);

    let (now, _) = view(&mut rt);
    let expected = start + f64::from(90.0 / w) * span;
    assert!((now - expected).abs() < 1e-3 * span, "panned by 90 points: {now} instead of {expected}");
    assert_eq!(rect(&rt, "timeline")[1], y_before, "the page stayed put");
}

#[test]
fn zoomed_in_a_swipe_starting_slightly_slanted_pans() {
    let mut rt = app_on(demo_core());
    open_recording(&mut rt);
    let at = over_tracks(&rt, 0.5);
    for _ in 0..10 {
        cmd_wheel(&mut rt, at, 30.0);
    }
    let (start, span) = view(&mut rt);
    let (_, w) = band(&rt);
    let y_before = rect(&rt, "timeline")[1];

    let mut deltas = vec![(-4.0, -3.0)];
    deltas.extend([(-8.0, -1.0); 20]);
    swipe(&mut rt, at, &deltas);

    let (now, _) = view(&mut rt);
    let expected = start + f64::from(164.0 / w) * span;
    assert!((now - expected).abs() < 1e-3 * span, "panned by 164 points: {now} instead of {expected}");
    assert_eq!(rect(&rt, "timeline")[1], y_before, "the page stayed put");
}

#[test]
fn zoomed_in_a_vertical_swipe_drifting_sideways_scrolls_the_page() {
    let mut rt = app_on(demo_core());
    open_recording(&mut rt);
    let at = over_tracks(&rt, 0.5);
    for _ in 0..10 {
        cmd_wheel(&mut rt, at, 30.0);
    }
    let before = view(&mut rt);
    wait(&mut rt, 0.3);
    let y_before = rect(&rt, "timeline")[1];

    // Its first delta goes more down than across; later ones drift sideways.
    let mut deltas = vec![(-2.0, -6.0)];
    deltas.extend([(-10.0, -20.0), (-25.0, -5.0), (0.0, -20.0)]);
    swipe(&mut rt, at, &deltas);

    assert!(rect(&rt, "timeline")[1] < y_before, "the page scrolled");
    assert_eq!(view(&mut rt), before, "the timeline did not pan");
}

/// The window rects of the ruler's labels, left to right.
fn ruler_labels(rt: &Runtime<App>) -> Vec<[f32; 4]> {
    // By its place, not its key: the whole view's labels have none (they did not before zooming).
    let mut out: Vec<[f32; 4]> = rt.elements().into_iter().filter(|e| !e.exiting && e.path.contains("/tl-ruler/") && e.text.is_some()).map(|e| e.rect).collect();
    out.sort_by(|a, b| a[0].total_cmp(&b[0]));
    out
}

/// The key of the ruler's label for instant `t` (whole seconds): a label keeps its key, and its
/// text, wherever the view puts it.
fn tick_key(t: f64) -> String {
    format!("tick{}", t.round() as u64)
}

#[test]
fn zooming_back_out_as_far_as_in_shows_exactly_the_whole_recording() {
    let mut rt = app_on(demo_core());
    open_recording(&mut rt);
    let whole = ruler_labels(&rt);
    assert_eq!(whole.len(), 4, "the 2 h 34 recording's ruler");
    let notch = |rt: &mut Runtime<App>, at: (f32, f32), dy: f32| {
        rt.wheel_event(WheelEvent::new(0.0, dy).at(at.0, at.1).mods(Mods { cmd: true, ..Mods::default() }).precise(false));
        settle(rt);
    };

    for (n, f) in [(1, 0.5), (3, 0.37), (10, 0.5), (7, 1.0)] {
        let at = over_tracks(&rt, f);
        for _ in 0..n {
            notch(&mut rt, at, 40.0);
        }
        assert!(state(&mut rt, |s| s.timeline_zoomed()));
        for _ in 0..n {
            notch(&mut rt, at, -40.0);
        }
        assert_eq!(state(&mut rt, |s| s.timeline), Viewport::FULL, "{n} notches in and out at {f}");
        assert_eq!(ruler_labels(&rt), whole, "the whole recording's ruler again");
    }

    // A trackpad's ⌘ + scroll of 140 points and back, in uneven deltas.
    let at = over_tracks(&rt, 0.3);
    for dy in [3.7, 12.0, 30.0, 0.3, 24.0, 30.0, 30.0, 10.0] {
        cmd_wheel(&mut rt, at, dy);
    }
    for dy in [-1.5, -28.5, -30.0, -30.0, -30.0, -20.0] {
        cmd_wheel(&mut rt, at, dy);
    }
    assert_eq!(state(&mut rt, |s| s.timeline), Viewport::FULL, "±140 points");
    assert_eq!(ruler_labels(&rt), whole);
}

#[test]
fn the_rulers_labels_stay_put_as_a_zoom_starts() {
    let mut rt = app_on(demo_core());
    open_recording(&mut rt);
    let (x0, w) = band(&rt);
    let whole = ruler_labels(&rt);
    let ticks = state(&mut rt, |s| s.timeline.ticks(s.recording().unwrap().duration.max(1.0), w));
    assert_eq!(whole.len(), ticks.1.len());

    // Each label drawn from `label_lead` left of its instant.
    let d = state(&mut rt, |s| s.recording().unwrap().duration.max(1.0));
    let lead = label_lead(ticks.0);
    for (r, &t) in whole.iter().zip(&ticks.1) {
        assert!((r[0] - (x0 + Viewport::FULL.x(t, d, w) - lead)).abs() < 0.01, "{t} s at {r:?}");
    }

    // A hair of zoom around the second label: its step stays, and so do its labels.
    let at = (whole[1][0] + lead, over_tracks(&rt, 0.0).1);
    cmd_wheel(&mut rt, at, 1.0);
    assert!(state(&mut rt, |s| s.timeline_zoomed()));
    let zoomed = ruler_labels(&rt);
    let (step, now) = state(&mut rt, |s| s.timeline.ticks(d, w));
    assert_eq!(step, ticks.0, "the whole recording's step");
    let v = state(&mut rt, |s| s.timeline);
    for (r, &t) in zoomed.iter().zip(&now) {
        assert_eq!(r[1], whole[0][1], "{t} s: at the same height as the whole recording's labels");
        assert!((r[0] - (x0 + v.x(t, d, w) - lead)).abs() < 0.01, "{t} s: drawn from {lead} points left of it, at {r:?}");
    }
    let i = now.iter().position(|&t| t == ticks.1[1]).expect("the second label still there");
    assert!((zoomed[i][0] - whole[1][0]).abs() < 0.05, "the label under the pointer held still: {:?} then {:?}", whole[1], zoomed[i]);
}

#[test]
fn only_a_plain_command_zero_shows_the_whole_recording_again() {
    let mut rt = app_on(demo_core());
    open_recording(&mut rt);
    let at = over_tracks(&rt, 0.5);
    for _ in 0..10 {
        cmd_wheel(&mut rt, at, 30.0);
    }
    let zoomed = view(&mut rt);

    for mods in [Mods { cmd: true, alt: true, ..Mods::default() }, Mods { cmd: true, shift: true, ..Mods::default() }, Mods { cmd: true, ctrl: true, logo: true, ..Mods::default() }] {
        press(&mut rt, rune::KeyEvent { key: rune::Key::Command('0'), mods });
        assert_eq!(view(&mut rt), zoomed, "{mods:?} + 0 leaves the zoom alone");
    }
    press(&mut rt, cmd('0'));
    assert!(!state(&mut rt, |s| s.timeline_zoomed()), "⌘0");
}

#[test]
fn starting_playback_out_of_view_lands_the_timeline_at_once() {
    let mut rt = app_on(demo_core());
    let m = open_recording(&mut rt);
    let d = m.duration.max(1.0);
    let (x0, w) = band(&rt);
    // The QA's case: 20 notches near the band's right end leave the playhead out of view.
    let at = over_tracks(&rt, 0.9);
    for _ in 0..20 {
        cmd_wheel(&mut rt, at, 30.0);
    }
    let before = state(&mut rt, |s| s.timeline);
    assert!(!state(&mut rt, |s| s.timeline.contains(s.pos, d)));

    // Space, then a single frame: the view jumps to the playhead and is drawn there at once.
    rt.key(key(' '));
    rt.frame(1.0 / 60.0);

    let (v, pos) = state(&mut rt, |s| (s.timeline, s.pos));
    assert_ne!(v, before, "the view moved to the playhead");
    let (step, ticks) = v.ticks(d, w);
    assert!(ticks.len() >= 3);
    for &t in &ticks {
        let r = rect(&rt, &tick_key(t));
        let x = x0 + v.x(t, d, w) - label_lead(step);
        assert!((r[0] - x).abs() < 0.5, "the label of {t} s at {}, not {x}: sliding", r[0]);
    }
    let r = rect(&rt, "playhead");
    let x = x0 + v.x(pos, d, w) - 1.0;
    assert!((r[0] - x).abs() < 2.0, "the playhead at {}, not {x}", r[0]);
    // Nothing on the timeline is on its way: what left is gone, what stays is where it goes (its
    // middle: a diamond turns about it).
    let off: Vec<_> = rt.elements().into_iter().filter(|e| e.path.contains("/timeline/") && (e.exiting || (e.rect[0] + e.rect[2] / 2.0 - e.target[0] - e.target[2] / 2.0).abs() > 0.5)).map(|e| (e.key, e.text, e.rect)).collect();
    assert!(off.is_empty(), "on the timeline, on their way: {off:?}");
}

#[test]
fn a_seek_within_the_view_still_moves_the_playhead_on_its_spring() {
    let mut rt = app_on(demo_core());
    let m = open_recording(&mut rt);
    let d = m.duration.max(1.0);
    let (x0, w) = band(&rt);
    // From the speakers' names: around the playhead, which stays in view.
    let names = (x0 - 60.0, over_tracks(&rt, 0.0).1);
    for _ in 0..10 {
        cmd_wheel(&mut rt, names, 30.0);
    }
    let before = state(&mut rt, |s| s.timeline);
    let from = rect(&rt, "playhead")[0];

    rt.key(named(rune::Key::Right));
    rt.frame(1.0 / 60.0);

    let (v, pos) = state(&mut rt, |s| (s.timeline, s.pos));
    assert_eq!(v, before, "ten seconds on: still in view");
    let to = x0 + v.x(pos, d, w) - 1.0;
    let now = rect(&rt, "playhead")[0];
    assert!(now < to - 1.0 && to - from > 5.0, "on its way from {from} to {to}: at {now}");
    wait(&mut rt, 0.5);
    assert!((rect(&rt, "playhead")[0] - to).abs() < 0.5);
}

#[test]
fn a_decision_or_marker_just_out_of_view_cannot_be_clicked() {
    let mut rt = app_on(demo_core());
    let m = open_recording(&mut rt);
    let d = m.duration.max(1.0);
    let (x0, w) = band(&rt);
    let i = m.markers.len() - 1;
    let j = m.decisions.len() - 1;
    for (key, instant) in [(format!("mk{i}"), m.markers[i].instant), (format!("dec{j}"), m.decisions[j].instant)] {
        // About a minute shown, the instant 3 points left of the band: drawn, it would be clipped.
        rt.update(|s, _| {
            s.timeline.reset();
            s.timeline.zoom_at(d / 56.0, 0.0, d, w);
            s.timeline.reveal(instant + 0.05 * 56.0 + 3.0 / f64::from(w) * 56.0, d);
        });
        settle(&mut rt);
        let v = state(&mut rt, |s| s.timeline);
        assert!((v.x(instant, d, w) + 3.0).abs() < 0.01, "{key} at {}", v.x(instant, d, w));
        assert!(!shown(&rt, &key), "{key} is not drawn");

        // On the « Décisions » label beside the band, and on the band's left edge: a seek there,
        // as on any empty stretch of the tracks (beside the band, to the start of the view), and
        // not to the instant out of view.
        let y = on_screen(&rt, "tl-events").1;
        for (x, at) in [(x0 - 4.0, 0.0), (x0 - 1.0, 0.0), (x0 + 1.0, 1.0)] {
            click_at(&mut rt, x, y);
            let (pos, playing) = state(&mut rt, |s| (s.pos, s.playing));
            let expected = v.time(at, d, w);
            assert!((pos - expected).abs() < 0.02 && !playing, "{key}: a click at {x} seeked to {pos} instead of {expected}");
        }
    }
}

#[test]
fn the_rulers_labels_are_never_wider_than_it_makes_room_for() {
    // Ten hours less a second: every hour a ruler labels.
    let mut long = greffier_core::demo::recordings().into_iter().filter(|m| m.status == Status::Done).max_by(|a, b| a.duration.total_cmp(&b.duration)).expect("a recording");
    long.duration = 35999.0;
    let mut rt = app_on(core_with(vec![long]));
    let id = state(&mut rt, |s| s.core.recordings()[0].id);
    tap(&mut rt, &format!("m{id}"));
    wait(&mut rt, 0.5);
    let (_, w) = band(&rt);
    let d = 35999.0;
    let check = |rt: &mut Runtime<App>, what: &str| {
        let step = state(rt, |s| s.timeline.ticks(d, w).0);
        let labels = ruler_labels(rt);
        assert!(!labels.is_empty(), "{what}");
        for r in labels {
            assert!(r[2] <= label_width(step), "{what}: a label {} points wide, room for {}", r[2], label_width(step));
        }
    };
    check(&mut rt, "the whole recording");
    // Each hour's five-minute steps, then each digit in every place of H:MM:SS
    // (n:nn:nn, the tens of minutes and seconds stopping at 5).
    for span in [3000.0, 5.0] {
        for n in 0..10u32 {
            let nn = f64::from(n.min(5) * 10 + n);
            let t = f64::from(n) * 3600.0 + if span < 300.0 { nn * 60.0 + nn } else { 0.0 };
            let t = t.min(d - span);
            rt.update(|s, _| {
                s.timeline.reset();
                s.timeline.zoom_at(d / span, 0.0, d, w);
                s.timeline.reveal(t + 0.05 * span, d);
            });
            settle(&mut rt);
            check(&mut rt, &format!("{span} s shown from {t} s"));
        }
    }
}

/// Nothing on the timeline is on its way: what left is gone, what stays is where it goes.
fn timeline_at_rest(rt: &Runtime<App>) -> Vec<(Option<String>, Option<String>, [f32; 4])> {
    rt.elements().into_iter().filter(|e| e.path.contains("/timeline/") && (e.exiting || (e.rect[0] + e.rect[2] / 2.0 - e.target[0] - e.target[2] / 2.0).abs() > 0.5)).map(|e| (e.key, e.text, e.rect)).collect()
}

#[test]
fn switching_recordings_while_zoomed_lands_the_new_timeline_at_once() {
    let mut rt = app_on(demo_core());
    let m = open_recording(&mut rt);
    let at = over_tracks(&rt, 0.5);
    for _ in 0..20 {
        cmd_wheel(&mut rt, at, 30.0);
    }
    let other = state(&mut rt, |s| s.core.recordings().iter().find(|o| o.id != m.id && o.status == Status::Done).expect("another recording").id);

    tap(&mut rt, &format!("m{other}"));

    assert_eq!(state(&mut rt, |s| s.timeline), Viewport::FULL);
    let off = timeline_at_rest(&rt);
    assert!(off.is_empty(), "the old zoomed timeline morphs into the new one: {off:?}");
}

#[test]
fn the_whole_view_keeps_a_marker_set_just_past_the_end() {
    // A marker set just before the capture stopped can land a hair past its duration.
    let mut recording = greffier_core::demo::recordings().into_iter().find(|m| m.status == Status::Done && !m.markers.is_empty()).expect("a recording with a marker");
    recording.markers[0].instant = recording.duration + 0.4;
    let mut rt = app_on(core_with(vec![recording]));
    let id = state(&mut rt, |s| s.core.recordings()[0].id);
    tap(&mut rt, &format!("m{id}"));
    wait(&mut rt, 0.5);

    assert!(shown(&rt, "mk0"), "the marker past the end is still drawn on the whole view");
}

#[test]
fn in_the_narrowest_window_the_whole_recordings_ruler_keeps_its_labels_apart() {
    // 980 points, the window's least width, on every processed recording (1 h 26 to 2 h 34, and
    // two of them made 1 h 30 long, the longest with steps of 10 minutes before): 12 points
    // between labels at least, as on the zoomed ruler.
    let mut recordings = greffier_core::demo::recordings();
    for (m, d) in recordings.iter_mut().filter(|m| m.status == Status::Done).zip([5400.0, 5399.0]) {
        m.duration = d;
    }
    let mut rt = app_sized(core_with(recordings), (980.0, 640.0));
    let ids: Vec<_> = state(&mut rt, |s| s.core.recordings().iter().filter(|m| m.status == Status::Done).map(|m| m.id).collect());
    assert!(ids.len() > 3);
    for id in ids {
        rt.update(move |s, _| s.open_at(id, 0.0));
        settle(&mut rt);
        let labels = ruler_labels(&rt);
        let d = state(&mut rt, |s| s.recording().unwrap().duration);
        assert!(!labels.is_empty(), "{d} s: a ruler");
        for pair in labels.windows(2) {
            let gap = pair[1][0] - (pair[0][0] + pair[0][2]);
            assert!(gap >= 12.0, "{d} s: labels {gap} points apart: {labels:?}");
        }
    }
}
