//! The timeline's visible stretch of a meeting: which instants its band shows, zoomed in or
//! out around the pointer and panned along the meeting, never past its start or end. The view
//! (`timeline.rs`) maps instants to points through it; the app keeps one per open meeting.
//! [`Swipe`] decides which wheel deltas pan it.

use rune::{GesturePhase, WheelEvent};

/// The shortest stretch a zoom shows: a few seconds fill the band.
pub const MIN_SPAN: f64 = 5.0;
/// Where an instant brought back into view lands, as a share of the band from its left edge:
/// playback then has the rest of the band ahead of it, as a DAW pages forward.
const LEAD: f64 = 0.05;

/// The visible stretch: from `start`, `span` seconds long. The whole meeting when `span` is
/// infinite, so it stays whole whatever the meeting's duration.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    start: f64,
    span: f64,
}

impl Default for Viewport {
    fn default() -> Self {
        Viewport::FULL
    }
}

impl Viewport {
    /// The whole meeting.
    pub const FULL: Viewport = Viewport { start: 0.0, span: f64::INFINITY };

    /// The visible stretch in a meeting of `duration` seconds: its start and its length.
    pub fn range(&self, duration: f64) -> (f64, f64) {
        let d = duration.max(0.0);
        let span = self.span.clamp(min_span(d), d.max(f64::MIN_POSITIVE));
        (self.start.clamp(0.0, (d - span).max(0.0)), span)
    }

    /// The whole meeting is shown.
    pub fn is_full(&self, duration: f64) -> bool {
        self.range(duration).1 >= duration
    }

    /// Instant `t` is in view.
    pub fn contains(&self, t: f64, duration: f64) -> bool {
        let (start, span) = self.range(duration);
        (start..=start + span).contains(&t)
    }

    /// Where instant `t` is drawn in a band `w` points wide (outside `0..=w` when out of view).
    pub fn x(&self, t: f64, duration: f64, w: f32) -> f32 {
        let (start, span) = self.range(duration);
        ((t - start) / span) as f32 * w
    }

    /// The instant drawn at `x` in a band `w` points wide.
    pub fn time(&self, x: f32, duration: f64, w: f32) -> f64 {
        let (start, span) = self.range(duration);
        start + f64::from(x / w.max(1.0)) * span
    }

    /// Zooms in by `factor` (out below 1), the instant at `x` staying at `x`, within the limits:
    /// from the whole meeting to [`MIN_SPAN`] seconds.
    pub fn zoom_at(&mut self, factor: f64, x: f32, duration: f64, w: f32) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let (start, span) = self.range(duration);
        let at = f64::from((x / w.max(1.0)).clamp(0.0, 1.0));
        let anchor = start + at * span;
        let next = (span / factor).clamp(min_span(duration), duration.max(0.0));
        self.set(anchor - at * next, next, duration);
    }

    /// Moves the content `dx` points right (earlier instants come into view), as a scroll does.
    pub fn pan(&mut self, dx: f32, duration: f64, w: f32) {
        let (start, span) = self.range(duration);
        self.set(start - f64::from(dx / w.max(1.0)) * span, span, duration);
    }

    /// Brings instant `t` into view when it is out of it, near the band's left edge.
    pub fn reveal(&mut self, t: f64, duration: f64) {
        if self.contains(t, duration) {
            return;
        }
        let (_, span) = self.range(duration);
        self.set(t - LEAD * span, span, duration);
    }

    /// Playback moved the playhead from `from` to `to` (one frame of it). The view follows the
    /// playhead whenever the stretch just played touches the view:
    ///
    /// - a playhead in view that leaves it pages the view forward, the playhead near its left
    ///   edge ([`Self::reveal`]);
    /// - a playhead behind the view (the user panned ahead of it) is picked up again as it
    ///   reaches the view, or jumps past it;
    /// - a playhead ahead of the view (the user panned back to an earlier part) is left alone,
    ///   so a look back during playback is not yanked away. Starting playback again, or a
    ///   seek, brings it back into view (`App::play`, `App::seek`).
    ///
    /// The app does not call it while the user drags the playhead (`App::scrubbing`).
    pub fn follow(&mut self, from: f64, to: f64, duration: f64) {
        let (start, span) = self.range(duration);
        if from.min(to) <= start + span && from.max(to) >= start {
            self.reveal(to, duration);
        }
    }

    /// Where a zoom asked for at `x` (in a band `w` points wide) holds still: `x` when it lies
    /// over the band; from outside it (the speakers' names), the playhead at `playhead` when it
    /// is in view, else the middle of the band.
    pub fn anchor(&self, x: f32, playhead: f64, duration: f64, w: f32) -> f32 {
        if (0.0..=w).contains(&x) {
            x
        } else if self.contains(playhead, duration) {
            self.x(playhead, duration, w)
        } else {
            w / 2.0
        }
    }

    /// Back to the whole meeting.
    pub fn reset(&mut self) {
        *self = Viewport::FULL;
    }

    /// The instants to label on the ruler of a band `w` points wide, and their step in seconds.
    /// The whole meeting keeps its steps of 5, 10 or 30 minutes; zoomed in, the step shrinks
    /// with the visible span ([`step`]) down to a second.
    pub fn ticks(&self, duration: f64, w: f32) -> (f64, Vec<f64>) {
        let (start, span) = self.range(duration);
        let step = if self.is_full(duration) { whole_step(duration) } else { step(span, duration, w) };
        // Clear of the band's edges by a third of a step, as the labels are centred on their tick.
        let mut t = ((start + step * 0.3) / step).ceil() * step;
        let mut out = Vec::new();
        while t < start + span - step * 0.3 {
            out.push(t);
            t += step;
        }
        (step, out)
    }

    fn set(&mut self, start: f64, span: f64, duration: f64) {
        *self = if span >= duration {
            Viewport::FULL
        } else {
            Viewport { start: start.clamp(0.0, (duration - span).max(0.0)), span }
        };
    }
}

/// The ruler's steps, in seconds.
const STEPS: [f64; 12] = [1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 900.0, 1800.0];
/// The least room, in points, between two ruler labels (a label in seconds is about 40 wide).
const LABEL_ROOM: f64 = 48.0;

/// The ruler's step for the whole of a meeting of `duration` seconds.
fn whole_step(duration: f64) -> f64 {
    if duration > 5400.0 {
        1800.0
    } else if duration > 1800.0 {
        600.0
    } else {
        300.0
    }
}

/// The ruler's step for `span` visible seconds of a meeting of `duration` seconds, in a band `w`
/// points wide: the shortest step that keeps labels as far apart, as a share of the band, as the
/// whole meeting's are ([`whole_step`] over the duration, at most a third of the band), and at
/// least [`LABEL_ROOM`] points apart. A span as long as the meeting thus picks the whole
/// meeting's step (for any meeting of 15 minutes or more), and zooming in shrinks the step only
/// once labels have room for the next one: the density changes continuously from the whole
/// meeting on.
fn step(span: f64, duration: f64, w: f32) -> f64 {
    let whole = whole_step(duration);
    let share = (whole / duration.max(1.0)).min(1.0 / 3.0);
    let fitting = (span * share).max(span * LABEL_ROOM / f64::from(w.max(1.0)));
    STEPS.into_iter().find(|&s| s >= fitting).unwrap_or(whole).min(whole)
}

/// Past this pause, a gesture whose end never came is over (as Rune ends a phased one).
const SWIPE_IDLE: f64 = 1.0;

/// Which wheel deltas pan the zoomed-in timeline. Rune hands a whole gesture to whoever takes its
/// first delta, so a gesture's first delta picks: mostly horizontal (or with Shift), the timeline
/// pans; else the page scrolls. A trackpad gesture the timeline took then pans by its horizontal
/// part to its end, its momentum included, however it drifts diagonal. A mouse wheel, which
/// reports no phases, picks at each delta.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Swipe {
    state: SwipeState,
    /// When the last delta came.
    at: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum SwipeState {
    /// No trackpad gesture under way, or a mouse wheel's: each delta picks for itself.
    #[default]
    Idle,
    /// Fingers touched down; no delta has picked the gesture's axis yet.
    Touch,
    /// The timeline took the gesture as a pan.
    Pan,
    /// The fingers lifted off a pan, whose momentum may follow.
    Lifted,
}

impl Swipe {
    /// The points to pan the timeline by for wheel delta `ev` arriving at `now` (seconds), or
    /// None when the delta is not the timeline's (the page scrolls with it).
    pub fn pan(&mut self, ev: &WheelEvent, now: f64) -> Option<f32> {
        use SwipeState::*;
        if now - self.at > SWIPE_IDLE {
            self.state = Idle;
        }
        self.at = now;
        // macOS already turns Shift + a mouse wheel into a horizontal delta; elsewhere it stays
        // vertical.
        let dx = if ev.mods.shift && ev.dx == 0.0 { ev.dy } else { ev.dx };
        if ev.phase == GesturePhase::Began {
            self.state = match (ev.momentum, self.state) {
                (true, Lifted) => Pan,
                (true, _) => Idle,
                (false, _) => Touch,
            };
        }
        let out = match self.state {
            Pan => Some(dx),
            _ if ev.dx == 0.0 && ev.dy == 0.0 => None,
            state => {
                let horizontal = ev.mods.shift || ev.dx.abs() > ev.dy.abs();
                self.state = if horizontal && state == Touch { Pan } else { Idle };
                horizontal.then_some(dx)
            }
        };
        if ev.phase == GesturePhase::Ended {
            self.state = if self.state == Pan && !ev.momentum { Lifted } else { Idle };
        }
        out
    }
}

/// The shortest stretch a meeting of `duration` seconds zooms to: one shorter than
/// [`MIN_SPAN`] does not zoom.
fn min_span(duration: f64) -> f64 {
    MIN_SPAN.min(duration.max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const D: f64 = 3600.0;
    const W: f32 = 1000.0;

    fn near(a: f64, b: f64, what: &str) {
        assert!((a - b).abs() < 1e-6, "{what}: {a} instead of {b}");
    }

    #[test]
    fn the_whole_meeting_spans_the_band() {
        let v = Viewport::default();
        assert!(v.is_full(D));
        assert_eq!(v.range(D), (0.0, D));
        assert_eq!(v.x(0.0, D, W), 0.0);
        assert_eq!(v.x(D, D, W), W);
        assert_eq!(v.x(D / 2.0, D, W), W / 2.0);
    }

    #[test]
    fn instants_and_points_map_back_and_forth_at_any_zoom() {
        let mut v = Viewport::default();
        v.zoom_at(37.0, 610.0, D, W);
        let (start, span) = v.range(D);
        for t in [start, start + span / 3.0, start + span] {
            // Points are f32: a thousandth of a second is well under a point at any zoom.
            assert!((v.time(v.x(t, D, W), D, W) - t).abs() < 1e-3, "round trip of {t}");
        }
        assert!(!v.is_full(D));
    }

    #[test]
    fn zooming_keeps_the_instant_under_the_pointer() {
        let mut v = Viewport::default();
        let x = 300.0;
        let under = v.time(x, D, W);
        v.zoom_at(4.0, x, D, W);
        near(v.time(x, D, W), under, "after zooming in");
        near(v.range(D).1, D / 4.0, "a quarter of the meeting");
        v.zoom_at(2.5, x, D, W);
        near(v.time(x, D, W), under, "after zooming in again");
        v.zoom_at(0.5, x, D, W);
        near(v.time(x, D, W), under, "after zooming out");
    }

    #[test]
    fn zooming_in_stops_at_a_few_seconds_and_out_at_the_whole_meeting() {
        let mut v = Viewport::default();
        v.zoom_at(1e6, 500.0, D, W);
        near(v.range(D).1, MIN_SPAN, "fully zoomed in");
        v.zoom_at(1e-6, 500.0, D, W);
        assert!(v.is_full(D), "fully zoomed out shows the whole meeting");
        assert_eq!(v, Viewport::FULL);
    }

    #[test]
    fn zooming_near_an_end_never_shows_past_it() {
        let mut v = Viewport::default();
        v.zoom_at(10.0, 0.0, D, W);
        assert_eq!(v.range(D).0, 0.0);
        v.zoom_at(0.5, 990.0, D, W);
        let (start, span) = v.range(D);
        assert!(start >= 0.0 && start + span <= D + 1e-9, "{start} + {span}");
        v.reset();
        v.zoom_at(10.0, W, D, W);
        let (start, span) = v.range(D);
        near(start + span, D, "anchored on the end");
    }

    #[test]
    fn a_meeting_shorter_than_the_shortest_zoom_does_not_zoom() {
        let mut v = Viewport::default();
        v.zoom_at(10.0, 200.0, 3.0, W);
        assert!(v.is_full(3.0));
        assert_eq!(v.range(3.0), (0.0, 3.0));
        v.pan(100.0, 3.0, W);
        assert_eq!(v.range(3.0), (0.0, 3.0));
    }

    #[test]
    fn panning_moves_the_view_and_stops_at_both_ends() {
        let mut v = Viewport::default();
        v.zoom_at(10.0, 500.0, D, W);
        let (start, span) = v.range(D);
        v.pan(-100.0, D, W);
        near(v.range(D).0, start + span / 10.0, "content moved left: later instants come in");
        v.pan(1e6, D, W);
        assert_eq!(v.range(D).0, 0.0);
        v.pan(-1e6, D, W);
        near(v.range(D).0, D - span, "at the end");
        near(v.range(D).1, span, "panning keeps the zoom");
    }

    #[test]
    fn panning_the_whole_meeting_does_nothing() {
        let mut v = Viewport::default();
        v.pan(-300.0, D, W);
        assert_eq!(v, Viewport::FULL);
    }

    #[test]
    fn playback_leaving_the_view_pages_forward_to_it() {
        let mut v = Viewport::default();
        v.zoom_at(D / 60.0, 0.0, D, W);
        assert_eq!(v.range(D), (0.0, 60.0));
        v.follow(30.0, 50.0, D);
        assert_eq!(v.range(D), (0.0, 60.0), "still in view: nothing moves");
        v.follow(59.9, 60.2, D);
        let (start, _) = v.range(D);
        assert!(start > 55.0 && start < 60.2, "paged to the playhead, near the left edge: {start}");
        assert!(v.contains(60.2, D));
    }

    #[test]
    fn a_playhead_panned_out_of_view_is_left_alone() {
        let mut v = Viewport::default();
        v.zoom_at(D / 60.0, 0.0, D, W);
        v.pan(-W * 10.0, D, W);
        let before = v;
        v.follow(30.0, 31.0, D);
        assert_eq!(v, before);
    }

    #[test]
    fn revealing_an_instant_brings_it_into_view_and_keeps_the_zoom() {
        let mut v = Viewport::default();
        v.zoom_at(D / 60.0, 0.0, D, W);
        v.reveal(30.0, D);
        assert_eq!(v.range(D), (0.0, 60.0), "already in view");
        v.reveal(2000.0, D);
        assert!(v.contains(2000.0, D));
        near(v.range(D).1, 60.0, "same zoom");
        v.reveal(D, D);
        near(v.range(D).0, D - 60.0, "never past the end");
        v.reveal(0.0, D);
        assert_eq!(v.range(D).0, 0.0);
    }

    #[test]
    fn the_ruler_keeps_its_steps_for_the_whole_meeting_and_shrinks_them_zoomed_in() {
        let v = Viewport::default();
        assert_eq!(v.ticks(D, W), (600.0, vec![600.0, 1200.0, 1800.0, 2400.0, 3000.0]));
        assert_eq!(v.ticks(7200.0, W).0, 1800.0);
        assert_eq!(v.ticks(1200.0, W).0, 300.0);

        let mut v = Viewport::default();
        v.zoom_at(1e6, 500.0, D, W);
        let (step, ticks) = v.ticks(D, W);
        assert_eq!(step, 1.0);
        let (start, span) = v.range(D);
        assert!(!ticks.is_empty() && ticks.iter().all(|&t| t > start && t < start + span));
    }

    #[test]
    fn a_playhead_behind_the_view_is_picked_up_as_it_reaches_it() {
        let mut v = Viewport::default();
        v.zoom_at(D / 60.0, 0.0, D, W);
        v.pan(-W * 2.0, D, W);
        assert_eq!(v.range(D), (120.0, 60.0));
        v.follow(100.0, 101.0, D);
        assert_eq!(v.range(D), (120.0, 60.0), "behind the view: left alone");
        v.follow(119.99, 120.01, D);
        assert_eq!(v.range(D), (120.0, 60.0), "reaching it: in view, nothing to move yet");
        v.follow(179.99, 180.01, D);
        assert!(v.range(D).0 > 120.0 && v.contains(180.01, D), "then followed as usual");
    }

    #[test]
    fn a_playhead_jumping_past_the_whole_view_is_followed() {
        let mut v = Viewport::default();
        v.zoom_at(D / 60.0, 0.0, D, W);
        v.pan(-W * 2.0, D, W);
        v.follow(110.0, 190.0, D);
        assert!(v.contains(190.0, D), "{:?}", v.range(D));
    }

    #[test]
    fn a_zoom_from_outside_the_band_holds_the_playhead_or_else_the_middle_still() {
        let mut v = Viewport::default();
        v.zoom_at(D / 60.0, 0.0, D, W);
        assert_eq!(v.anchor(250.0, 30.0, D, W), 250.0, "over the band: the pointer");
        assert_eq!(v.anchor(W, 30.0, D, W), W, "its right edge is still the band");
        near(f64::from(v.anchor(-80.0, 30.0, D, W)), f64::from(W / 2.0), "the names: the playhead at 0:30");
        near(f64::from(v.anchor(-80.0, 15.0, D, W)), f64::from(W / 4.0), "the playhead at 0:15");
        assert_eq!(v.anchor(-80.0, 2000.0, D, W), W / 2.0, "the playhead out of view: the middle");
        assert_eq!(v.anchor(W + 10.0, 2000.0, D, W), W / 2.0);

        // Zoomed from the names with the playhead in view, it stays in view where it was.
        let x = v.x(15.0, D, W);
        v.zoom_at(2.0, v.anchor(-80.0, 15.0, D, W), D, W);
        near(f64::from(v.x(15.0, D, W)), f64::from(x), "the playhead held still");
    }

    #[test]
    fn a_span_as_long_as_the_meeting_picks_the_whole_meetings_step() {
        for d in [900.0, 1500.0, 1800.0, 1801.0, 3600.0, 5400.0, 5401.0, 9262.0, 18000.0] {
            for w in [400.0, 560.0, 1300.0] {
                assert_eq!(step(d, d, w), whole_step(d), "{d} s in {w} points");
                assert_eq!(step(d * 0.98, d, w), whole_step(d), "zoomed in by 2%: {d} s in {w} points");
            }
        }
    }

    #[test]
    fn the_ruler_step_shrinks_steadily_down_to_a_second() {
        // A 2 h 34 meeting (the demo's longest), its band 1300 points wide.
        let (d, w) = (9262.0, 1300.0);
        let mut last = whole_step(d);
        let mut span = d;
        while span > MIN_SPAN {
            let s = step(span, d, w);
            assert!(s <= last, "the step never grows as the span shrinks: {s} after {last} at {span} s");
            // Never more labels than the whole meeting has, give or take one at the edges.
            assert!(span / s <= d / whole_step(d) + 1.0, "{} labels at {span} s", span / s);
            last = s;
            span *= 0.97;
        }
        assert_eq!(step(MIN_SPAN, d, w), 1.0);
        // Half the meeting: 15-minute steps, as far apart as the whole meeting's 30-minute ones.
        assert_eq!(step(d / 2.0, d, w), 900.0);
    }

    #[test]
    fn a_ruler_zoomed_in_by_a_hair_keeps_its_labels() {
        let (d, w) = (9262.0, 1300.0);
        let full = Viewport::default().ticks(d, w);
        assert_eq!(full, (1800.0, vec![1800.0, 3600.0, 5400.0, 7200.0]));
        let mut v = Viewport::default();
        v.zoom_at(1.02, w / 2.0, d, w);
        let (step, ticks) = v.ticks(d, w);
        assert_eq!(step, 1800.0);
        assert!(ticks.len() <= 4, "{ticks:?}");
    }

    fn wheel(dx: f32, dy: f32, phase: GesturePhase) -> WheelEvent {
        WheelEvent::new(dx, dy).phase(phase)
    }

    #[test]
    fn a_swipe_taken_as_a_pan_keeps_panning_by_its_horizontal_part_as_it_drifts() {
        use GesturePhase::*;
        let mut s = Swipe::default();
        assert_eq!(s.pan(&wheel(-20.0, -3.0, Began), 0.0), Some(-20.0), "mostly horizontal: a pan");
        assert_eq!(s.pan(&wheel(-10.0, -25.0, Moved), 0.01), Some(-10.0), "drifting diagonal");
        assert_eq!(s.pan(&wheel(0.0, -8.0, Moved), 0.02), Some(0.0), "even straight down: kept, by nothing");
        assert_eq!(s.pan(&wheel(0.0, 0.0, Ended), 0.03), Some(0.0));
        // Its momentum is the same gesture.
        let mut coast = wheel(-6.0, -9.0, Began);
        coast.momentum = true;
        assert_eq!(s.pan(&coast, 0.05), Some(-6.0));
        coast.phase = Moved;
        assert_eq!(s.pan(&coast, 0.06), Some(-6.0));
        coast.phase = Ended;
        assert_eq!(s.pan(&coast, 0.07), Some(-6.0));
        // The next gesture picks afresh.
        assert_eq!(s.pan(&wheel(-2.0, -30.0, Began), 2.0), None, "mostly vertical: the page's");
    }

    #[test]
    fn a_swipe_picks_its_axis_at_its_first_delta_even_after_an_empty_began() {
        use GesturePhase::*;
        let mut s = Swipe::default();
        assert_eq!(s.pan(&wheel(0.0, 0.0, Began), 0.0), None);
        assert_eq!(s.pan(&wheel(-12.0, 4.0, Moved), 0.01), Some(-12.0));
        assert_eq!(s.pan(&wheel(-3.0, 15.0, Moved), 0.02), Some(-3.0), "kept");

        let mut s = Swipe::default();
        assert_eq!(s.pan(&wheel(1.0, -12.0, Began), 0.0), None, "vertical: the page scrolls");
        assert_eq!(s.pan(&wheel(-30.0, -1.0, Moved), 0.01), Some(-30.0), "(Rune keeps it the page's anyway)");
    }

    #[test]
    fn a_mouse_wheel_picks_at_each_delta() {
        let mut s = Swipe::default();
        let shift = rune::Mods { shift: true, ..rune::Mods::default() };
        assert_eq!(s.pan(&WheelEvent::new(0.0, 40.0).mods(shift), 0.0), Some(40.0), "Shift + wheel pans");
        assert_eq!(s.pan(&WheelEvent::new(40.0, 0.0), 0.05), Some(40.0), "as macOS turns it");
        assert_eq!(s.pan(&WheelEvent::new(0.0, -120.0), 0.1), None, "a plain wheel scrolls the page");
    }

    #[test]
    fn a_pan_whose_end_never_came_is_over_after_a_pause() {
        use GesturePhase::*;
        let mut s = Swipe::default();
        assert_eq!(s.pan(&wheel(-20.0, 0.0, Began), 0.0), Some(-20.0));
        assert_eq!(s.pan(&wheel(0.0, -120.0, Moved), 5.0), None, "a wheel much later scrolls the page");
    }
}
