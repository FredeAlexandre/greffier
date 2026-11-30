//! Which screen a recording follows: the one where the mouse is active.
//!
//! [`Follower`] is a state machine with no clock and no system call: it is fed timestamped
//! pointer [`Observation`]s (the screen the pointer is on, whether the mouse was used) and the
//! list of connected screens, and answers with a decision ("switch to screen X") or nothing. The
//! capture applies the decisions.
//!
//! The activity rule: the recording switches to another screen once the mouse has been active
//! there for [`DEBOUNCE`], counted from the pointer's first observation on that screen.
//! - Only time spent using the mouse counts: each observation where the pointer moved, or a button
//!   was pressed, something dragged or the wheel scrolled, adds the time since the previous
//!   observation (at most [`MAX_STEP`], so that a stalled poll does not count as seconds of
//!   activity). A mouse left alone pauses the countdown, without resetting it; the keyboard does
//!   not count. Clicks, drags and scrolls are read from macOS's "seconds since the last one",
//!   which it updates only about twice a second: [`ClickDetector`] turns those readings into
//!   activity.
//! - Seeing the pointer on any other screen (back on the recorded one, or on a third) resets the
//!   countdown: crossing a screen edge, or going back and forth near it, never switches.
//! - A position on no screen (the pointer between two screens during a reconfiguration) is
//!   ignored.
//!
//! Screens plugged or unplugged: a screen never declared connected is followed like any other (the
//! capture looks it up when the decision comes). When the list of screens no longer has the
//! recorded one, the machine decides, with no countdown, to fall back on the screen the pointer was
//! last seen on, or else on the first connected one. But a live switch cannot save the stream:
//! ScreenCaptureKit stops it as soon as its screen goes, before the capture's poll sees the list
//! change. The capture then opens a new stream on [`Follower::fallback`] (the same choice), a few
//! hundred milliseconds later, and says so with [`Follower::restarted`]. A switch the capture could not
//! apply ([`Follower::failed`]) brings the machine back to the screen still recorded, and that
//! screen is left aside until the list of screens changes.

use std::time::Duration;

/// A screen, by its CoreGraphics id (`CGDirectDisplayID`).
pub type DisplayId = u32;

/// How long the mouse must be active on another screen before the recording follows it. Two
/// seconds: long enough that crossing a screen, or passing over it on the way to a menu, does not
/// switch; short enough that the recording is on the right screen by the time the user does
/// something worth seeing there.
pub const DEBOUNCE: Duration = Duration::from_secs(2);

/// The most one observation can add to the countdown: 2.5 polls at the capture's 10 Hz.
pub const MAX_STEP: Duration = Duration::from_millis(250);

/// Where the pointer was at a given time, and whether the mouse was used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Observation {
    /// Since any fixed origin (the start of the recording); never goes back.
    pub at: Duration,
    /// The screen under the pointer; `None` if it is on none.
    pub display: Option<DisplayId>,
    /// The pointer moved since the previous observation.
    pub moved: bool,
    /// A mouse button was pressed, something dragged or the wheel scrolled since the previous
    /// observation.
    pub clicked_or_scrolled: bool,
}

/// The screen the pointer is gaining on the recorded one.
#[derive(Clone, Copy, Debug)]
struct Candidate {
    display: DisplayId,
    /// Activity counted so far.
    activity: Duration,
}

#[derive(Debug)]
pub struct Follower {
    current: DisplayId,
    /// The screen recorded before the last decision, to come back to if it fails.
    previous: DisplayId,
    candidate: Option<Candidate>,
    /// The time of the previous observation.
    last_at: Option<Duration>,
    /// The last screen the pointer was seen on.
    pointer: Option<DisplayId>,
    /// The connected screens, once known.
    connected: Option<Vec<DisplayId>>,
    /// Screens the capture could not switch to, left aside until the list of screens changes.
    unavailable: Vec<DisplayId>,
}

impl Follower {
    /// Follows `initial`, the screen recorded at the start.
    pub fn new(initial: DisplayId) -> Follower {
        Follower { current: initial, previous: initial, candidate: None, last_at: None, pointer: None, connected: None, unavailable: Vec::new() }
    }

    /// The screen being recorded.
    pub fn current(&self) -> DisplayId {
        self.current
    }

    /// Takes a pointer observation into account; returns the screen to switch to, if any.
    pub fn observe(&mut self, observation: Observation) -> Option<DisplayId> {
        let Observation { at, display, moved, clicked_or_scrolled } = observation;
        let step = self.last_at.replace(at).map_or(Duration::ZERO, |last| at.saturating_sub(last).min(MAX_STEP));
        let display = display?;
        self.pointer = Some(display);
        // The recorded screen was unplugged and the fallback failed: try another one.
        if self.connected.as_ref().is_some_and(|c| !c.contains(&self.current)) {
            return self.fall_back();
        }
        if display == self.current || self.unavailable.contains(&display) {
            self.candidate = None;
            return None;
        }
        let candidate = match &mut self.candidate {
            Some(c) if c.display == display => {
                if moved || clicked_or_scrolled {
                    c.activity += step;
                }
                c
            }
            // First seen on this screen: the step before was spent elsewhere.
            _ => self.candidate.insert(Candidate { display, activity: Duration::ZERO }),
        };
        if candidate.activity >= DEBOUNCE {
            return Some(self.switch(display));
        }
        None
    }

    /// The connected screens changed (or are known for the first time); returns the screen to
    /// switch to if the recorded one is gone.
    pub fn displays_changed(&mut self, connected: &[DisplayId]) -> Option<DisplayId> {
        self.connected = Some(connected.to_vec());
        self.unavailable.clear();
        if self.candidate.is_some_and(|c| !connected.contains(&c.display)) {
            self.candidate = None;
        }
        if connected.contains(&self.current) {
            return None;
        }
        self.fall_back()
    }

    /// The capture could not apply the last decision: it still records the previous screen.
    pub fn failed(&mut self) {
        if !self.unavailable.contains(&self.current) {
            self.unavailable.push(self.current);
        }
        self.current = self.previous;
        self.candidate = None;
    }

    /// The screen to restart the capture on when the recorded one is lost: among `connected`, the
    /// pointer's screen, else the first one (the main screen). Those in `avoid` (already tried in
    /// vain) come last but are not ruled out: the list of screens may be stale. Failed switches do
    /// not count (they may have failed only because the stream was dying), nor does the screen the
    /// machine thinks is recorded (it may have just been decided, as the stream was lost).
    pub fn fallback(&self, connected: &[DisplayId], avoid: &[DisplayId]) -> Option<DisplayId> {
        self.pick(connected, |d| !avoid.contains(d)).or_else(|| self.pick(connected, |_| true))
    }

    /// The capture restarted on `display` on its own (the recorded screen was lost).
    pub fn restarted(&mut self, display: DisplayId) {
        self.current = display;
        self.previous = display;
        self.candidate = None;
    }

    /// Among the `connected` screens that `fit`: the pointer's, else the first one.
    fn pick(&self, connected: &[DisplayId], fits: impl Fn(&DisplayId) -> bool) -> Option<DisplayId> {
        self.pointer.filter(|p| connected.contains(p) && fits(p)).or_else(|| connected.iter().copied().find(|d| fits(d)))
    }

    /// The recorded screen is gone: the pointer's screen if it is connected, else the first one,
    /// leaving aside those that could not be switched to.
    fn fall_back(&mut self) -> Option<DisplayId> {
        let connected = self.connected.clone().unwrap_or_default();
        let target = self.pick(&connected, |d| !self.unavailable.contains(d))?;
        Some(self.switch(target))
    }

    fn switch(&mut self, target: DisplayId) -> DisplayId {
        self.previous = self.current;
        self.current = target;
        self.candidate = None;
        target
    }
}

/// How much lower than expected a reading must be to mean a new event: the readings follow the
/// clock to within a few milliseconds.
pub const READING_MARGIN: f64 = 0.05;

/// How long a detected click or scroll counts as the mouse being used. macOS updates the time of
/// the last event about every 0.45 s however often it happens (and late: it never reads below
/// about 0.5 s), so a scroll that lasts shows as one new event every half second: 0.6 s keeps it
/// active from one to the next.
pub const CLICK_HOLD: Duration = Duration::from_millis(600);

/// A new click, drag or scroll happened between two readings of "seconds since the last one"
/// taken `elapsed` seconds apart: without one, the reading grows with the clock; with one, it
/// starts again from (about) zero.
pub fn new_click_or_scroll(previous: f64, current: f64, elapsed: f64) -> bool {
    current + READING_MARGIN < previous + elapsed
}

/// Turns the successive readings of "seconds since the last click, drag or scroll" into "the mouse
/// was used", for [`Observation::clicked_or_scrolled`].
#[derive(Debug, Default)]
pub struct ClickDetector {
    /// The previous reading and its time.
    last: Option<(Duration, f64)>,
    /// When the last new event was detected.
    detected: Option<Duration>,
}

impl ClickDetector {
    /// Takes the reading at `at`; returns whether the mouse counts as used.
    pub fn read(&mut self, at: Duration, seconds_since_last: f64) -> bool {
        if let Some((before, previous)) = self.last
            && new_click_or_scroll(previous, seconds_since_last, at.saturating_sub(before).as_secs_f64())
        {
            self.detected = Some(at);
        }
        self.last = Some((at, seconds_since_last));
        self.detected.is_some_and(|d| at.saturating_sub(d) <= CLICK_HOLD)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUILT_IN: DisplayId = 1;
    const EXTERNAL: DisplayId = 2;
    const THIRD: DisplayId = 3;
    /// The capture's poll interval.
    const POLL: Duration = Duration::from_millis(100);

    /// What the hand does with the mouse between two observations.
    #[derive(Clone, Copy)]
    enum Hand {
        Moves,
        /// Clicks, drags or scrolls without moving the pointer.
        Clicks,
        Rests,
    }
    use Hand::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Feeds one observation every [`POLL`] from `from` (included) to `to` (excluded), on
    /// `display`; returns the decisions with their time.
    fn feed(f: &mut Follower, display: Option<DisplayId>, hand: Hand, from: Duration, to: Duration) -> Vec<(Duration, DisplayId)> {
        let mut decisions = Vec::new();
        let mut at = from;
        while at < to {
            if let Some(d) = f.observe(Observation { at, display, moved: matches!(hand, Moves), clicked_or_scrolled: matches!(hand, Clicks) }) {
                decisions.push((at, d));
            }
            at += POLL;
        }
        decisions
    }

    fn observe(f: &mut Follower, at: Duration, display: DisplayId, hand: Hand) -> Option<DisplayId> {
        f.observe(Observation { at, display: Some(display), moved: matches!(hand, Moves), clicked_or_scrolled: matches!(hand, Clicks) })
    }

    #[test]
    fn a_single_screen_never_switches() {
        let mut f = Follower::new(BUILT_IN);
        assert_eq!(f.displays_changed(&[BUILT_IN]), None);
        assert_eq!(feed(&mut f, Some(BUILT_IN), Moves, ms(0), ms(60_000)), []);
        assert_eq!(feed(&mut f, Some(BUILT_IN), Clicks, ms(60_000), ms(70_000)), []);
        assert_eq!(feed(&mut f, None, Moves, ms(70_000), ms(71_000)), [], "a position on no screen");
        assert_eq!(f.current(), BUILT_IN);
    }

    #[test]
    fn sustained_activity_on_another_screen_switches_after_exactly_the_debounce() {
        let mut f = Follower::new(BUILT_IN);
        f.displays_changed(&[BUILT_IN, EXTERNAL]);
        assert_eq!(feed(&mut f, Some(BUILT_IN), Moves, ms(0), ms(10_000)), []);
        // First seen on the external screen at 10 s: the switch comes at 12 s, not a poll before.
        assert_eq!(feed(&mut f, Some(EXTERNAL), Moves, ms(10_000), ms(15_000)), [(ms(12_000), EXTERNAL)]);
        assert_eq!(f.current(), EXTERNAL);
        // And back, under the same rule.
        assert_eq!(feed(&mut f, Some(BUILT_IN), Moves, ms(15_000), ms(20_000)), [(ms(17_000), BUILT_IN)]);
        assert_eq!(f.current(), BUILT_IN);
    }

    #[test]
    fn clicks_drags_and_scrolls_count_as_activity_even_without_moving() {
        let mut f = Follower::new(BUILT_IN);
        f.displays_changed(&[BUILT_IN, EXTERNAL]);
        // The pointer arrives on the external screen, then stays put while the user scrolls a
        // document and clicks in it.
        assert_eq!(observe(&mut f, ms(0), EXTERNAL, Moves), None);
        assert_eq!(feed(&mut f, Some(EXTERNAL), Clicks, ms(100), ms(1_000)), []);
        assert_eq!(feed(&mut f, Some(EXTERNAL), Rests, ms(1_000), ms(5_000)), [], "reading: the countdown pauses");
        assert_eq!(feed(&mut f, Some(EXTERNAL), Clicks, ms(5_000), ms(7_000)), [(ms(6_000), EXTERNAL)]);
    }

    #[test]
    fn a_brief_crossing_and_coming_back_does_not_switch() {
        let mut f = Follower::new(BUILT_IN);
        f.displays_changed(&[BUILT_IN, EXTERNAL]);
        assert_eq!(feed(&mut f, Some(EXTERNAL), Moves, ms(0), ms(1_900)), []);
        assert_eq!(feed(&mut f, Some(BUILT_IN), Moves, ms(1_900), ms(2_000)), [], "back on the recorded screen for one poll");
        // The countdown starts over: 1.9 s more on the external screen is still not enough.
        assert_eq!(feed(&mut f, Some(EXTERNAL), Moves, ms(2_000), ms(3_900)), []);
        assert_eq!(f.current(), BUILT_IN);
    }

    #[test]
    fn a_pointer_resting_on_another_screen_pauses_the_countdown_without_resetting_it() {
        let mut f = Follower::new(BUILT_IN);
        f.displays_changed(&[BUILT_IN, EXTERNAL]);
        // Parked there without moving: no activity, however long.
        assert_eq!(feed(&mut f, Some(EXTERNAL), Rests, ms(0), ms(30_000)), []);
        // 1 s of movement (ten polls, each counting the 100 ms before it), a long rest (reading),
        // then the second it lacks.
        assert_eq!(feed(&mut f, Some(EXTERNAL), Moves, ms(30_000), ms(31_000)), []);
        assert_eq!(feed(&mut f, Some(EXTERNAL), Rests, ms(31_000), ms(41_000)), []);
        assert_eq!(feed(&mut f, Some(EXTERNAL), Moves, ms(41_000), ms(45_000)), [(ms(41_900), EXTERNAL)]);
    }

    #[test]
    fn a_stalled_poll_counts_as_one_step_at_most() {
        let mut f = Follower::new(BUILT_IN);
        f.displays_changed(&[BUILT_IN, EXTERNAL]);
        observe(&mut f, ms(0), EXTERNAL, Moves);
        // Five seconds without observations, then a movement: only MAX_STEP of activity.
        assert_eq!(observe(&mut f, ms(5_000), EXTERNAL, Moves), None);
        let before = (DEBOUNCE - MAX_STEP).as_millis() as u64;
        assert_eq!(feed(&mut f, Some(EXTERNAL), Moves, ms(5_100), ms(5_000 + before)), []);
        assert_eq!(observe(&mut f, ms(5_000 + before), EXTERNAL, Moves), Some(EXTERNAL));
    }

    #[test]
    fn going_back_and_forth_near_an_edge_never_flickers() {
        let mut f = Follower::new(BUILT_IN);
        f.displays_changed(&[BUILT_IN, EXTERNAL]);
        let mut at = ms(0);
        for i in 0..200 {
            // 1.5 s on one side, 0.3 s on the other, a minute long.
            let (display, length) = if i % 2 == 0 { (EXTERNAL, 1_500) } else { (BUILT_IN, 300) };
            assert_eq!(feed(&mut f, Some(display), Moves, at, at + ms(length)), [], "flicker at {at:?}");
            at += ms(length);
        }
        assert_eq!(f.current(), BUILT_IN);
    }

    #[test]
    fn a_third_screen_restarts_the_countdown() {
        let mut f = Follower::new(BUILT_IN);
        f.displays_changed(&[BUILT_IN, EXTERNAL, THIRD]);
        assert_eq!(feed(&mut f, Some(EXTERNAL), Moves, ms(0), ms(1_500)), []);
        assert_eq!(feed(&mut f, Some(THIRD), Moves, ms(1_500), ms(3_000)), []);
        assert_eq!(feed(&mut f, Some(EXTERNAL), Moves, ms(3_000), ms(4_900)), []);
        assert_eq!(feed(&mut f, Some(EXTERNAL), Moves, ms(4_900), ms(5_100)), [(ms(5_000), EXTERNAL)]);
    }

    #[test]
    fn a_position_on_no_screen_neither_counts_nor_resets() {
        let mut f = Follower::new(BUILT_IN);
        f.displays_changed(&[BUILT_IN, EXTERNAL]);
        assert_eq!(feed(&mut f, Some(EXTERNAL), Moves, ms(0), ms(1_000)), []);
        assert_eq!(feed(&mut f, None, Moves, ms(1_000), ms(3_000)), []);
        // 0.9 s before the gap; the step after it counts one poll (100 ms): 2 s at 4 s.
        assert_eq!(feed(&mut f, Some(EXTERNAL), Moves, ms(3_000), ms(4_100)), [(ms(4_000), EXTERNAL)]);
    }

    #[test]
    fn the_recorded_screen_unplugged_falls_back_at_once_to_the_pointers_screen() {
        let mut f = Follower::new(EXTERNAL);
        f.displays_changed(&[BUILT_IN, EXTERNAL, THIRD]);
        feed(&mut f, Some(THIRD), Rests, ms(0), ms(500));
        assert_eq!(f.displays_changed(&[BUILT_IN, THIRD]), Some(THIRD), "the pointer is on the third screen");
        assert_eq!(f.current(), THIRD);
        assert_eq!(f.displays_changed(&[BUILT_IN]), Some(BUILT_IN), "the pointer's screen is gone too: the first one");
        assert_eq!(f.displays_changed(&[]), None, "no screen at all: nothing to switch to");
        assert_eq!(f.current(), BUILT_IN);
    }

    #[test]
    fn a_screen_unplugged_during_its_countdown_is_forgotten() {
        let mut f = Follower::new(BUILT_IN);
        f.displays_changed(&[BUILT_IN, EXTERNAL]);
        assert_eq!(feed(&mut f, Some(EXTERNAL), Moves, ms(0), ms(1_500)), []);
        assert_eq!(f.displays_changed(&[BUILT_IN]), None, "the recorded screen is still there");
        // Plugged back: its countdown starts over.
        assert_eq!(f.displays_changed(&[BUILT_IN, EXTERNAL]), None);
        assert_eq!(feed(&mut f, Some(EXTERNAL), Moves, ms(1_600), ms(3_500)), []);
        assert_eq!(feed(&mut f, Some(EXTERNAL), Moves, ms(3_500), ms(3_700)), [(ms(3_600), EXTERNAL)]);
    }

    #[test]
    fn an_unknown_screen_is_followed_like_any_other() {
        // Plugged in after the last list of screens: the capture looks it up on the decision.
        let mut f = Follower::new(BUILT_IN);
        f.displays_changed(&[BUILT_IN]);
        assert_eq!(feed(&mut f, Some(7), Moves, ms(0), ms(2_100)), [(ms(2_000), 7)]);
        // A list of screens without it: it is gone, back to one that is there.
        assert_eq!(f.displays_changed(&[BUILT_IN]), Some(BUILT_IN));
    }

    #[test]
    fn without_a_list_of_screens_the_pointer_is_still_followed() {
        let mut f = Follower::new(BUILT_IN);
        assert_eq!(feed(&mut f, Some(EXTERNAL), Moves, ms(0), ms(2_100)), [(ms(2_000), EXTERNAL)]);
    }

    #[test]
    fn a_screen_that_cannot_be_switched_to_is_left_aside_until_the_screens_change() {
        let mut f = Follower::new(BUILT_IN);
        f.displays_changed(&[BUILT_IN, EXTERNAL]);
        assert_eq!(feed(&mut f, Some(EXTERNAL), Moves, ms(0), ms(2_100)), [(ms(2_000), EXTERNAL)]);
        f.failed();
        assert_eq!(f.current(), BUILT_IN);
        // No retry (and no new failure to log), however long the mouse is active there.
        assert_eq!(feed(&mut f, Some(EXTERNAL), Moves, ms(2_100), ms(60_000)), []);
        // A screen plugged or unplugged: it is tried again, after a new countdown.
        assert_eq!(f.displays_changed(&[BUILT_IN, EXTERNAL, THIRD]), None);
        assert_eq!(feed(&mut f, Some(EXTERNAL), Moves, ms(60_000), ms(62_100)), [(ms(62_000), EXTERNAL)]);
    }

    #[test]
    fn a_failed_fallback_tries_the_next_screen_then_gives_up() {
        let mut f = Follower::new(EXTERNAL);
        f.displays_changed(&[BUILT_IN, EXTERNAL, THIRD]);
        observe(&mut f, ms(0), THIRD, Rests);
        assert_eq!(f.displays_changed(&[BUILT_IN, THIRD]), Some(THIRD));
        f.failed();
        assert_eq!(f.current(), EXTERNAL, "still recording the unplugged screen, as far as the capture knows");
        assert_eq!(observe(&mut f, ms(100), THIRD, Rests), Some(BUILT_IN), "the pointer's screen failed: the next one");
        f.failed();
        assert_eq!(feed(&mut f, Some(THIRD), Moves, ms(200), ms(10_000)), [], "every screen failed: wait for the list to change");
    }

    #[test]
    fn the_screen_to_restart_on_is_the_pointers_else_the_first_one() {
        let mut f = Follower::new(EXTERNAL);
        f.displays_changed(&[BUILT_IN, EXTERNAL, THIRD]);
        observe(&mut f, ms(0), THIRD, Rests);
        assert_eq!(f.fallback(&[BUILT_IN, THIRD], &[]), Some(THIRD), "the pointer's screen");
        // The pointer was on the lost screen: the first one (the main screen).
        observe(&mut f, ms(100), EXTERNAL, Rests);
        assert_eq!(f.fallback(&[BUILT_IN, THIRD], &[]), Some(BUILT_IN));
        assert_eq!(f.fallback(&[], &[]), None, "no screen at all");
    }

    #[test]
    fn the_restart_does_not_rule_out_the_screen_the_machine_thinks_is_recorded() {
        // The poll saw the followed screen go and decided to fall back on the built-in one just as
        // ScreenCaptureKit stopped the stream: the built-in screen is still the one to restart on.
        let mut f = Follower::new(BUILT_IN);
        f.displays_changed(&[BUILT_IN, EXTERNAL, 10]);
        assert_eq!(feed(&mut f, Some(10), Moves, ms(0), ms(2_100)), [(ms(2_000), 10)]);
        assert_eq!(f.displays_changed(&[BUILT_IN, EXTERNAL]), Some(BUILT_IN));
        assert_eq!(f.fallback(&[BUILT_IN, EXTERNAL], &[]), Some(BUILT_IN));
    }

    #[test]
    fn the_restart_ignores_failed_switches_and_tries_other_screens_first_but_rules_none_out() {
        let mut f = Follower::new(BUILT_IN);
        f.displays_changed(&[BUILT_IN, EXTERNAL, THIRD]);
        assert_eq!(feed(&mut f, Some(EXTERNAL), Moves, ms(0), ms(2_100)), [(ms(2_000), EXTERNAL)]);
        f.failed();
        // The built-in screen is lost while the pointer is on the external one. Switching to it
        // failed, but maybe only because the stream was dying: the pointer's screen all the same.
        assert_eq!(f.fallback(&[EXTERNAL, THIRD], &[]), Some(EXTERNAL));
        // A restart already tried in vain on the third one (a stale list of screens): the others.
        assert_eq!(f.fallback(&[BUILT_IN, EXTERNAL, THIRD], &[BUILT_IN, THIRD]), Some(EXTERNAL));
        // Everything was tried: try again rather than give up (a new stream may work).
        assert_eq!(f.fallback(&[EXTERNAL], &[EXTERNAL]), Some(EXTERNAL));
    }

    #[test]
    fn after_a_restart_the_new_screen_is_the_recorded_one() {
        let mut f = Follower::new(EXTERNAL);
        f.displays_changed(&[BUILT_IN, EXTERNAL, THIRD]);
        assert_eq!(feed(&mut f, Some(THIRD), Moves, ms(0), ms(1_500)), []);
        f.restarted(BUILT_IN);
        assert_eq!(f.current(), BUILT_IN);
        assert_eq!(f.displays_changed(&[BUILT_IN, THIRD]), None, "the lost screen leaving the list changes nothing");
        // The countdown on the third screen starts over.
        assert_eq!(feed(&mut f, Some(THIRD), Moves, ms(1_500), ms(3_400)), []);
        assert_eq!(feed(&mut f, Some(THIRD), Moves, ms(3_400), ms(3_600)), [(ms(3_500), THIRD)]);
        // And a failure afterwards goes back to the screen of the restart.
        f.failed();
        assert_eq!(f.current(), BUILT_IN);
    }

    #[test]
    fn a_reading_lower_than_the_clock_says_means_a_new_event() {
        // No event: the reading grows with the clock.
        assert!(!new_click_or_scroll(346.149, 346.252, 0.100));
        assert!(!new_click_or_scroll(0.51, 0.616, 0.105));
        // A few milliseconds of jitter either way is not an event.
        assert!(!new_click_or_scroll(0.616, 0.69, 0.1));
        assert!(!new_click_or_scroll(0.616, 0.75, 0.1));
        // An event: the reading starts again (from about 0.5 s on this Mac, never 0).
        assert!(new_click_or_scroll(347.955, 0.51, 0.05));
        assert!(new_click_or_scroll(0.992, 0.547, 0.05));
        // Even when the reading looks larger than before, if less than the time elapsed: a stalled
        // poll of 2 s during which an event happened 0.5 s ago.
        assert!(new_click_or_scroll(0.3, 0.5, 2.0));
    }

    /// Readings taken on this Mac every 100 ms while scroll events were posted every 100 ms from
    /// 1.5 s to 3.0 s (`CGEventSourceSecondsSinceLastEventType`, scroll wheel).
    const SCROLLING: [(u64, f64); 25] = [
        (1_000, 347.149), (1_100, 347.256), (1_200, 347.363), (1_300, 347.469), (1_400, 347.576), (1_500, 347.680), (1_600, 347.795), (1_700, 347.900),
        (1_800, 0.510), (1_900, 0.616), (2_000, 0.726), (2_100, 0.834), (2_200, 0.940), (2_300, 0.547), (2_400, 0.651), (2_500, 0.760), (2_600, 0.870),
        (2_700, 0.971), (2_800, 0.577), (2_900, 0.687), (3_000, 0.795), (3_100, 0.899), (3_200, 0.507), (3_300, 0.611), (3_400, 0.716),
    ];

    #[test]
    fn a_lasting_scroll_keeps_the_mouse_used_from_one_update_to_the_next() {
        let mut d = ClickDetector::default();
        let used: Vec<(u64, bool)> = SCROLLING.iter().map(|&(at, r)| (at, d.read(ms(at), r))).collect();
        let from_to = |a: u64, b: u64| used.iter().filter(|(at, _)| (a..b).contains(at)).all(|(_, u)| *u);
        assert!(used.iter().filter(|(at, _)| *at < 1_800).all(|(_, u)| !*u), "before the first update: {used:?}");
        // From the first update to 0.6 s after the last one (the last update comes 0.2 s after
        // the scroll, as the first did): used throughout.
        assert!(from_to(1_800, 3_800), "{used:?}");
    }

    #[test]
    fn a_single_click_counts_for_the_hold_only() {
        let mut d = ClickDetector::default();
        assert!(!d.read(ms(0), 40.0), "the first reading says nothing");
        assert!(!d.read(ms(100), 40.1));
        assert!(d.read(ms(200), 0.5), "a click");
        assert!(d.read(ms(700), 1.0));
        assert!(d.read(ms(800), 1.1), "still within 0.6 s of the click's detection");
        assert!(!d.read(ms(900), 1.2), "the hold is over");
        assert!(!d.read(ms(5_000), 5.3));
    }
}
