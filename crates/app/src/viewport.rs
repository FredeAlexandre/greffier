//! The timeline's visible stretch of a meeting: which instants its band shows, zoomed in or
//! out around the pointer and panned along the meeting, never past its start or end. The view
//! (`timeline.rs`) maps instants to points through it; the app keeps one per open meeting.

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

    /// Playback moved from `from` to `to`: when that takes the playhead out of view, the view
    /// pages to it. A playhead the user already panned away from stays where it is.
    pub fn follow(&mut self, from: f64, to: f64, duration: f64) {
        if self.contains(from, duration) {
            self.reveal(to, duration);
        }
    }

    /// Back to the whole meeting.
    pub fn reset(&mut self) {
        *self = Viewport::FULL;
    }

    /// The instants to label on the ruler of a band `w` points wide, and their step in seconds.
    /// The whole meeting keeps its steps of 5, 10 or 30 minutes; zoomed in, the step shrinks
    /// down to a second so that labels stay about 80 points apart.
    pub fn ticks(&self, duration: f64, w: f32) -> (f64, Vec<f64>) {
        let (start, span) = self.range(duration);
        let whole = if duration > 5400.0 {
            1800.0
        } else if duration > 1800.0 {
            600.0
        } else {
            300.0
        };
        let step = if self.is_full(duration) {
            whole
        } else {
            let fitting = span * 80.0 / f64::from(w.max(1.0));
            STEPS.into_iter().find(|&s| s >= fitting).unwrap_or(whole).min(whole)
        };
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
const STEPS: [f64; 13] = [1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 900.0, 1800.0, 3600.0];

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
}
