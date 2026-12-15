//! The timeline's visible stretch of a recording: which instants its band shows, zoomed in or
//! out around the pointer and panned along the recording, never past its start or end. The view
//! (`timeline.rs`) maps instants to points through it; the app keeps one per open recording.
//! [`Swipe`] decides which wheel deltas pan it.

use rune::{GesturePhase, WheelEvent};

/// The shortest stretch a zoom shows: a few seconds fill the band.
pub const MIN_SPAN: f64 = 5.0;
/// Zooming out to a stretch within this share of the whole recording shows the whole recording:
/// zooming back out as far as in lands there exactly, though its factors' rounding leaves the
/// span a hair short. A hundredth of a percent: that rounding is about 1e-15 per zoom, and on a
/// band of under 1,500 points the difference is at most 0.15 point. Only zooming out snaps, so
/// that any zoom in, however slight (a slow pinch's 1e-4 steps), leaves the whole recording.
const WHOLE: f64 = 1e-4;
/// Where an instant brought back into view lands, as a share of the band from its left edge:
/// playback then has the rest of the band ahead of it, as a DAW pages forward.
const LEAD: f64 = 0.05;

/// The visible stretch: from `start`, `span` seconds long. The whole recording when `span` is
/// infinite, so it stays whole whatever the recording's duration.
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
    /// The whole recording.
    pub const FULL: Viewport = Viewport { start: 0.0, span: f64::INFINITY };

    /// The visible stretch in a recording of `duration` seconds: its start and its length.
    pub fn range(&self, duration: f64) -> (f64, f64) {
        let d = duration.max(0.0);
        let span = self.span.clamp(min_span(d), d.max(f64::MIN_POSITIVE));
        (self.start.clamp(0.0, (d - span).max(0.0)), span)
    }

    /// The whole recording is shown.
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
        start + f64::from(x) / f64::from(w.max(1.0)) * span
    }

    /// Zooms in by `factor` (out below 1), the instant at `x` staying at `x`, within the limits:
    /// from the whole recording to [`MIN_SPAN`] seconds.
    pub fn zoom_at(&mut self, factor: f64, x: f32, duration: f64, w: f32) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let (start, span) = self.range(duration);
        let at = (f64::from(x) / f64::from(w.max(1.0))).clamp(0.0, 1.0);
        let anchor = start + at * span;
        let next = (span / factor).clamp(min_span(duration), duration.max(0.0));
        if next > span && next >= duration * (1.0 - WHOLE) {
            *self = Viewport::FULL;
        } else {
            self.set(anchor - at * next, next, duration);
        }
    }

    /// Moves the content `dx` points right (earlier instants come into view), as a scroll does.
    pub fn pan(&mut self, dx: f32, duration: f64, w: f32) {
        let (start, span) = self.range(duration);
        self.set(start - f64::from(dx) / f64::from(w.max(1.0)) * span, span, duration);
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

    /// Back to the whole recording.
    pub fn reset(&mut self) {
        *self = Viewport::FULL;
    }

    /// The instants to label on the ruler of a band `w` points wide, and their step in seconds.
    /// The whole recording keeps its ruler from before zooming: steps of 5, 10 or 30 minutes (or
    /// longer, in a band too narrow for them: [`whole_step`]), its labels from one step in, while
    /// more than 0.3 of a step clear of the end. Zoomed in, the step shrinks with the
    /// visible span ([`step`]) down to a second, and every label, drawn from [`label_lead`] left
    /// of its instant, lies whole on the band.
    pub fn ticks(&self, duration: f64, w: f32) -> (f64, Vec<f64>) {
        let (start, span) = self.range(duration);
        let mut out = Vec::new();
        if self.is_full(duration) {
            let step = whole_step(duration, w);
            let mut t = step;
            while t < duration - step * 0.3 {
                out.push(t);
                t += step;
            }
            return (step, out);
        }
        let step = step(span, duration, w);
        let per_point = span / f64::from(w.max(1.0));
        let (lead, width) = (f64::from(label_lead(step)), f64::from(label_width(step)));
        let mut t = ((start + lead * per_point) / step).ceil() * step;
        while t <= start + span - (width - lead) * per_point {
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

/// Points of ⌘ + wheel per e-fold of zoom.
const WHEEL_ZOOM: f64 = 100.0;

/// The zoom factor for `dy` points of ⌘ + wheel; a delta counts for at most 30 points (a notch).
pub fn wheel_zoom(dy: f32) -> f64 {
    (f64::from(dy.clamp(-30.0, 30.0)) / WHEEL_ZOOM).exp()
}

/// The zoom factor for a pinch of `delta` (macOS's magnification: +1 doubles).
pub fn pinch_zoom(delta: f32) -> f64 {
    (1.0 + f64::from(delta)).max(0.01)
}

/// The ruler's steps, in seconds: no two next to each other more than 2.5 times apart.
const STEPS: [f64; 12] = [1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 900.0, 1800.0];
/// The least room, in points, between two ruler labels.
const LABEL_GAP: f64 = 12.0;
/// Zoomed in, labels stand at least this share of the band apart (unless the whole recording's
/// stand closer): the next step up being at most 2.5 times longer ([`STEPS`]), the band then
/// always holds three of them.
const SPREAD: f64 = 3.0 * 2.5;

/// Instant `t` as the ruler labels it at `step`: H:MM:SS at every step, as the player says it,
/// so that "0:05" is never read as five seconds, nor "1:14" as 1 min 14 s.
pub fn label(t: f64, _step: f64) -> String {
    crate::ui::ts(t)
}

/// The widest a ruler label at `step` is, in points ([`label`] in the ruler's font, under ten
/// hours): H:MM:SS measures up to about 45.1 points. The app's tests check every digit against
/// it (`tests/timeline_zoom.rs`).
pub fn label_width(_step: f64) -> f32 {
    46.0
}

/// How far left of its instant a ruler label at `step` is drawn, in points: a little under half
/// its width, so that it stands about its instant, its middle up to a few points right of it
/// (labels 41 to 45 points wide, from 19 points left: 1.5 to 3.5 points right).
pub fn label_lead(_step: f64) -> f32 {
    19.0
}

/// The ruler's step for the whole of a recording of `duration` seconds, in a band `w` points wide:
/// 5 minutes up to half an hour, 10 minutes up to an hour and a half, 30 minutes beyond, as
/// before zooming existed; but never so short that labels stand closer than a label's width and
/// a [`LABEL_GAP`] (the narrowest window holds a 1 h 30 recording's 10-minute labels 56 points
/// apart): then the next of 10 minutes, 30 minutes, an hour or two.
fn whole_step(duration: f64, w: f32) -> f64 {
    let usual = if duration > 5400.0 {
        1800.0
    } else if duration > 1800.0 {
        600.0
    } else {
        300.0
    };
    let least = f64::from(label_width(usual)) + LABEL_GAP;
    [300.0, 600.0, 1800.0, 3600.0, 7200.0].into_iter().filter(|&s| s >= usual).find(|&s| s / duration.max(1.0) * f64::from(w.max(1.0)) >= least).unwrap_or(7200.0)
}

/// The ruler's step for `span` visible seconds of a recording of `duration` seconds, in a band `w`
/// points wide: the shortest whose labels stand as far apart as the whole recording's, or a
/// [`SPREAD`]th of the band if that is closer, and never closer than a label's width and a
/// [`LABEL_GAP`]. Zooming in from the whole recording thus keeps its step at first, and the band
/// always shows at least three labels.
fn step(span: f64, duration: f64, w: f32) -> f64 {
    let whole = whole_step(duration, w);
    let w = f64::from(w.max(1.0));
    let whole_apart = whole / duration.max(1.0) * w;
    STEPS
        .into_iter()
        .find(|&s| {
            let lw = f64::from(label_width(s));
            let least = whole_apart.min((w - lw) / SPREAD).max(lw + LABEL_GAP);
            s / span * w >= least
        })
        .unwrap_or(whole)
        .min(whole)
}

/// Past this pause, a gesture whose end never came is over (as Rune ends a phased one).
const SWIPE_IDLE: f64 = 1.0;

/// Delta (`dx`, `dy`) goes more across than down, however little. Rune hands a whole gesture to
/// whoever takes its first delta (its `WheelOwner`) and never asks again, and a slow pan on a
/// trackpad starts with deltas of a point or two: any threshold on that first delta hands such a
/// pan to the page, which has nothing to scroll across, and loses it. The cost: a vertical swipe
/// whose very first delta goes sideways pans the zoomed timeline instead of scrolling the page.
fn across(dx: f32, dy: f32) -> bool {
    dx.abs() > dy.abs()
}

/// Which wheel deltas pan the zoomed-in timeline. Rune hands a whole gesture to whoever takes its
/// first delta, so a gesture's first delta picks: more across than down ([`across`]) or with
/// Shift, the timeline pans; else the page scrolls. A trackpad gesture the timeline took then
/// pans by its horizontal part to its end, its momentum included, however it drifts diagonal. A
/// mouse wheel, which reports no phases, picks at each delta.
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
                let horizontal = ev.mods.shift || across(ev.dx, ev.dy);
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

/// The shortest stretch a recording of `duration` seconds zooms to: one shorter than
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
    fn the_whole_recording_spans_the_band() {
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
        near(v.range(D).1, D / 4.0, "a quarter of the recording");
        v.zoom_at(2.5, x, D, W);
        near(v.time(x, D, W), under, "after zooming in again");
        v.zoom_at(0.5, x, D, W);
        near(v.time(x, D, W), under, "after zooming out");
    }

    #[test]
    fn zooming_in_stops_at_a_few_seconds_and_out_at_the_whole_recording() {
        let mut v = Viewport::default();
        v.zoom_at(1e6, 500.0, D, W);
        near(v.range(D).1, MIN_SPAN, "fully zoomed in");
        v.zoom_at(1e-6, 500.0, D, W);
        assert!(v.is_full(D), "fully zoomed out shows the whole recording");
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
    fn a_recording_shorter_than_the_shortest_zoom_does_not_zoom() {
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
    fn panning_the_whole_recording_does_nothing() {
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
    fn the_ruler_keeps_its_steps_for_the_whole_recording_and_shrinks_them_zoomed_in() {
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
    fn the_whole_recording_keeps_its_ruler_however_few_labels_it_has() {
        // As before zooming existed: a third of a step clear of either end.
        assert_eq!(Viewport::FULL.ticks(1801.0, 884.0), (600.0, vec![600.0, 1200.0]));
        assert_eq!(Viewport::FULL.ticks(900.0, 500.0), (300.0, vec![300.0, 600.0]));
        assert_eq!(Viewport::FULL.ticks(8.0, 884.0), (300.0, vec![]));
    }

    #[test]
    fn a_span_as_long_as_the_recording_picks_the_whole_recordings_step() {
        // 2 h 34, 50 min and 24 min: four labels on the whole recording, kept as the zoom starts.
        for d in [9262.0, 3000.0, 1440.0] {
            for w in [500.0, 884.0, 1400.0] {
                let mut v = Viewport::default();
                v.zoom_at(1.02, w / 2.0, d, w);
                assert_eq!(v.ticks(d, w).0, whole_step(d, w), "{d} s in {w} points");
            }
        }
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
        assert!(full.1.iter().all(|t| ticks.contains(t)) && ticks.len() <= full.1.len() + 1, "{ticks:?}");
    }

    #[test]
    fn ruler_labels_read_hours_minutes_and_seconds_at_every_step() {
        // As the player says it: "0:05" could be read as five seconds, "1:14" as 1 min 14 s.
        assert_eq!(label(300.0, 300.0), "0:05:00");
        assert_eq!(label(4440.0, 300.0), "1:14:00");
        assert_eq!(label(4200.0, 1800.0), "1:10:00");
        assert_eq!(label(4440.0, 60.0), "1:14:00");
        assert_eq!(label(4445.0, 5.0), "1:14:05");
        assert_eq!(label(20.0, 1.0), "0:00:20");
    }

    /// Every zoom from the whole recording of `d` seconds down to the shortest, in a band `w`
    /// points wide, zooming in by 3% at a time around `at` (a share of the band).
    fn zoom_sweep(d: f64, w: f32, at: f32) -> Vec<Viewport> {
        let mut v = Viewport::default();
        let mut out = Vec::new();
        while v.range(d).1 > MIN_SPAN + 1e-9 {
            v.zoom_at(1.03, at * w, d, w);
            out.push(v);
        }
        out
    }

    #[test]
    fn zoomed_in_the_ruler_always_shows_a_readable_scale() {
        // 8 s, 24 min, 50 min, 2 h 34; a narrow window, the default one, a wide one.
        for d in [8.0, 1440.0, 3000.0, 9262.0] {
            for w in [500.0, 884.0, 1400.0] {
                for at in [0.0, 0.37, 1.0] {
                    let mut last: Option<(f64, usize)> = None;
                    for v in zoom_sweep(d, w, at) {
                        let (step, ticks) = v.ticks(d, w);
                        let what = format!("{d} s in {w} points around {at}, {:.2} s shown, a step of {step} s: {ticks:?}", v.range(d).1);
                        let (lw, lead) = (f64::from(label_width(step)), f64::from(label_lead(step)));
                        let xs: Vec<f64> = ticks.iter().map(|&t| f64::from(v.x(t, d, w))).collect();
                        assert!(ticks.len() >= 3, "at least three labels: {what}");
                        assert!(xs.iter().all(|&x| x - lead >= -1e-3 && x - lead + lw <= f64::from(w) + 1e-3), "every label whole on the band: {what}");
                        assert!(xs.windows(2).all(|p| p[1] - p[0] >= lw + LABEL_GAP - 1e-3), "labels never touch: {what}");
                        if let Some((last_step, n)) = last {
                            // The step only ever shrinks. The count of labels changes by one at
                            // either edge as it passes a label, or with the step: at most 2.5
                            // times as many (`STEPS`), give or take one at either edge.
                            assert!(step <= last_step, "the step never grows zooming in: {what}");
                            let most = if step == last_step { n + 2 } else { ((n + 1) as f64 * last_step / step).floor() as usize + 1 };
                            assert!(ticks.len() + 2 >= n && ticks.len() <= most, "{n} labels, then: {what}");
                        }
                        last = Some((step, ticks.len()));
                    }
                }
            }
        }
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
    fn a_swipe_whose_first_delta_goes_more_across_than_down_pans_however_slow() {
        use GesturePhase::*;
        // A slow, deliberate pan: a point or two at a time from the start.
        let mut s = Swipe::default();
        assert_eq!(s.pan(&wheel(-1.0, 0.0, Began), 0.0), Some(-1.0), "a point across: a pan");
        for i in 1..60 {
            assert_eq!(s.pan(&wheel(-2.0, 0.0, Moved), 0.016 * f64::from(i)), Some(-2.0));
        }
        // Slightly slanted, then straightening out.
        let mut s = Swipe::default();
        assert_eq!(s.pan(&wheel(-4.0, -3.0, Began), 0.0), Some(-4.0), "more across than down");
        assert_eq!(s.pan(&wheel(-8.0, -1.0, Moved), 0.01), Some(-8.0));
        let mut s = Swipe::default();
        assert_eq!(s.pan(&wheel(-2.0, -1.0, Began), 0.0), Some(-2.0));
        assert_eq!(s.pan(&wheel(-1.0, -4.0, Moved), 0.01), Some(-1.0), "then kept");
        // The accepted cost: a vertical swipe whose very first delta goes sideways pans, to its end.
        let mut s = Swipe::default();
        assert_eq!(s.pan(&wheel(-1.0, 0.0, Began), 0.0), Some(-1.0));
        assert_eq!(s.pan(&wheel(0.0, -20.0, Moved), 0.01), Some(0.0), "kept, by nothing");
    }

    #[test]
    fn a_swipe_whose_first_delta_goes_as_far_down_as_across_or_further_is_the_pages() {
        use GesturePhase::*;
        for (dx, dy) in [(-3.0, -3.0), (-1.0, -2.0), (0.0, -1.0), (2.0, 6.0), (-6.0, -20.0)] {
            let mut s = Swipe::default();
            assert_eq!(s.pan(&wheel(dx, dy, Began), 0.0), None, "({dx}, {dy})");
        }
    }

    /// The recordings and bands the zoom is checked on: 8 s, 24 min, 50 min, the demo's 2 h 34,
    /// ten hours; a narrow window, the default one, a wide one.
    const DURATIONS: [f64; 5] = [8.0, 1440.0, 3000.0, 9261.932479627472, 36000.0];
    const BANDS: [f32; 3] = [500.0, 884.0, 1400.0];

    #[test]
    fn zooming_back_out_as_far_as_in_shows_exactly_the_whole_recording() {
        for d in DURATIONS {
            for w in BANDS {
                for at in [0.0, 0.37, 0.5, 1.0] {
                    // n notches of a mouse wheel in, then n out.
                    for n in 1..=10 {
                        let mut v = Viewport::default();
                        for _ in 0..n {
                            v.zoom_at(wheel_zoom(40.0), at * w, d, w);
                        }
                        for _ in 0..n {
                            v.zoom_at(wheel_zoom(-40.0), at * w, d, w);
                        }
                        assert_eq!(v, Viewport::FULL, "{n} notches in and out around {at} of {w} points, {d} s");
                    }
                    // A trackpad's ⌘ + scroll of 140 points and back, in uneven deltas.
                    let mut v = Viewport::default();
                    for dy in [3.7, 12.0, 30.0, 0.3, 24.0, 30.0, 30.0, 10.0] {
                        v.zoom_at(wheel_zoom(dy), at * w, d, w);
                    }
                    for dy in [-1.5, -28.5, -30.0, -30.0, -30.0, -20.0] {
                        v.zoom_at(wheel_zoom(dy), at * w, d, w);
                    }
                    assert_eq!(v, Viewport::FULL, "±140 points around {at} of {w} points, {d} s");
                }
            }
        }
    }

    #[test]
    fn the_least_zoom_a_trackpad_asks_for_still_leaves_the_whole_recording() {
        for d in DURATIONS {
            let mut v = Viewport::default();
            v.zoom_at(wheel_zoom(0.1), 300.0, d, W);
            assert!(!v.is_full(d), "a tenth of a point of ⌘ + scroll, {d} s");
            let mut v = Viewport::default();
            v.zoom_at(pinch_zoom(0.001), 300.0, d, W);
            assert!(!v.is_full(d), "a pinch of a thousandth, {d} s");
        }
    }

    #[test]
    fn the_slowest_pinch_still_zooms_in_from_the_whole_recording() {
        for d in DURATIONS {
            for delta in [1e-4, 5e-5, 1e-6] {
                let mut v = Viewport::default();
                v.zoom_at(pinch_zoom(delta), 300.0, d, W);
                assert!(!v.is_full(d), "a pinch of {delta}, {d} s");
                let mut last = v.range(d).1;
                for _ in 0..20 {
                    v.zoom_at(pinch_zoom(delta), 300.0, d, W);
                    let span = v.range(d).1;
                    assert!(span < last, "a pinch of {delta} goes on zooming in, {d} s: {span} after {last}");
                    last = span;
                }
            }
        }
    }

    #[test]
    fn a_slow_pinch_in_then_out_returns_exactly_to_the_whole_recording() {
        for d in DURATIONS {
            for delta in [1e-4f32, 1e-3, 0.05] {
                for at in [0.0, 0.37, 1.0] {
                    let mut v = Viewport::default();
                    for _ in 0..30 {
                        v.zoom_at(pinch_zoom(delta), at * W, d, W);
                    }
                    assert!(!v.is_full(d));
                    // Out by as much, each step undoing one in (their product a hair off 1).
                    for _ in 0..30 {
                        v.zoom_at(1.0 / pinch_zoom(delta), at * W, d, W);
                    }
                    assert_eq!(v, Viewport::FULL, "a pinch of {delta} around {at}, {d} s");
                }
            }
        }
    }

    #[test]
    fn the_whole_recordings_ruler_is_the_one_from_before_zooming_for_every_duration() {
        // origin/main's ruler, as it was: every step from the first, while a third of a step
        // clear of the end.
        fn before(duration: f64) -> (f64, Vec<f64>) {
            let step = if duration > 5400.0 { 1800.0 } else if duration > 1800.0 { 600.0 } else { 300.0 };
            let mut out = Vec::new();
            let mut t = step;
            while t < duration - step * 0.3 {
                out.push(t);
                t += step;
            }
            (step, out)
        }
        // Those landing exactly a third of a step past a label: 43:00, 53:00, 21:30, 1:39:00.
        for d in [2580.0, 3180.0, 1290.0, 5940.0] {
            assert_eq!(Viewport::FULL.ticks(d, W), before(d), "{d} s");
        }
        for d in (1..=36000).map(|s| f64::from(s) / 2.0) {
            assert_eq!(Viewport::FULL.ticks(d, W), before(d), "{d} s");
        }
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
