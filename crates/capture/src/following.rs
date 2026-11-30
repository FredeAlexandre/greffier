//! Which screen a recording follows: the one where the mouse is active.
//!
//! [`Follower`] is a state machine with no clock and no system call: it is fed timestamped
//! pointer [`Observation`]s (the screen the pointer is on, whether it moved) and the list of
//! connected screens, and answers with a decision ("switch to screen X") or nothing. The capture
//! applies the decisions.
//!
//! The activity rule: the recording switches to another screen once the pointer has been active
//! there for [`DEBOUNCE`], counted from its first observation on that screen.
//! - Only time spent moving counts: each observation where the pointer moved adds the time since
//!   the previous observation (at most [`MAX_STEP`], so that a stalled poll does not count as
//!   seconds of activity). A pointer resting still pauses the countdown, without resetting it.
//! - Seeing the pointer on any other screen (back on the recorded one, or on a third) resets the
//!   countdown: crossing a screen edge, or going back and forth near it, never switches.
//! - A position on no screen (the pointer between two screens during a reconfiguration) is
//!   ignored.
//!
//! Screens plugged or unplugged: if the recorded screen disappears, the recording switches at once,
//! with no countdown, to the screen the pointer was last seen on, or else to the first connected
//! one. A screen never declared connected is followed like any other: the capture looks it up when
//! the decision comes. A switch the capture could not apply ([`Follower::failed`]) brings the
//! machine back to the screen still recorded, and nothing is decided for [`RETRY_DELAY`].

use std::time::Duration;

/// A screen, by its CoreGraphics id (`CGDirectDisplayID`).
pub type DisplayId = u32;

/// How long the pointer must be active on another screen before the recording follows it. Two
/// seconds: long enough that crossing a screen, or passing over it on the way to a menu, does not
/// switch; short enough that the recording is on the right screen by the time the user does
/// something worth seeing there.
pub const DEBOUNCE: Duration = Duration::from_secs(2);

/// The most one observation can add to the countdown: 2.5 polls at the capture's 10 Hz.
pub const MAX_STEP: Duration = Duration::from_millis(250);

/// How long nothing is decided after a switch the capture could not apply.
pub const RETRY_DELAY: Duration = Duration::from_secs(5);

/// Where the pointer was at a given time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Observation {
    /// Since any fixed origin (the start of the recording); never goes back.
    pub at: Duration,
    /// The screen under the pointer; `None` if it is on none.
    pub display: Option<DisplayId>,
    /// The pointer moved since the previous observation.
    pub moved: bool,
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
    /// No decision before this time (after a failed switch).
    quiet_until: Option<Duration>,
}

impl Follower {
    /// Follows `initial`, the screen recorded at the start.
    pub fn new(initial: DisplayId) -> Follower {
        Follower { current: initial, previous: initial, candidate: None, last_at: None, pointer: None, connected: None, quiet_until: None }
    }

    /// The screen being recorded.
    pub fn current(&self) -> DisplayId {
        self.current
    }

    /// Takes a pointer observation into account; returns the screen to switch to, if any.
    pub fn observe(&mut self, observation: Observation) -> Option<DisplayId> {
        let Observation { at, display, moved } = observation;
        let step = self.last_at.replace(at).map_or(Duration::ZERO, |last| at.saturating_sub(last).min(MAX_STEP));
        let display = display?;
        self.pointer = Some(display);
        if self.quiet(at) {
            self.candidate = None;
            return None;
        }
        // The recorded screen was unplugged and the fallback failed: try again.
        if self.connected.as_ref().is_some_and(|c| !c.contains(&self.current)) {
            return self.fall_back();
        }
        if display == self.current {
            self.candidate = None;
            return None;
        }
        let candidate = match &mut self.candidate {
            Some(c) if c.display == display => {
                if moved {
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
    pub fn displays_changed(&mut self, connected: &[DisplayId], at: Duration) -> Option<DisplayId> {
        self.connected = Some(connected.to_vec());
        if self.candidate.is_some_and(|c| !connected.contains(&c.display)) {
            self.candidate = None;
        }
        if connected.contains(&self.current) || self.quiet(at) {
            return None;
        }
        self.fall_back()
    }

    /// The capture could not apply the last decision: it still records the previous screen.
    pub fn failed(&mut self, at: Duration) {
        self.current = self.previous;
        self.candidate = None;
        self.quiet_until = Some(at + RETRY_DELAY);
    }

    fn quiet(&self, at: Duration) -> bool {
        self.quiet_until.is_some_and(|until| at < until)
    }

    /// The recorded screen is gone: the pointer's screen if it is connected, else the first one.
    fn fall_back(&mut self) -> Option<DisplayId> {
        let connected = self.connected.as_deref().unwrap_or_default();
        let target = self.pointer.filter(|p| connected.contains(p)).or_else(|| connected.first().copied())?;
        Some(self.switch(target))
    }

    fn switch(&mut self, target: DisplayId) -> DisplayId {
        self.previous = self.current;
        self.current = target;
        self.candidate = None;
        target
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

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Feeds one observation every [`POLL`] from `from` (included) to `to` (excluded), on
    /// `display`; returns the decisions with their time.
    fn feed(f: &mut Follower, display: Option<DisplayId>, moved: bool, from: Duration, to: Duration) -> Vec<(Duration, DisplayId)> {
        let mut decisions = Vec::new();
        let mut at = from;
        while at < to {
            if let Some(d) = f.observe(Observation { at, display, moved }) {
                decisions.push((at, d));
            }
            at += POLL;
        }
        decisions
    }

    fn connected(f: &mut Follower, displays: &[DisplayId]) -> Option<DisplayId> {
        f.displays_changed(displays, Duration::ZERO)
    }

    #[test]
    fn a_single_screen_never_switches() {
        let mut f = Follower::new(BUILT_IN);
        assert_eq!(connected(&mut f, &[BUILT_IN]), None);
        assert_eq!(feed(&mut f, Some(BUILT_IN), true, ms(0), ms(60_000)), []);
        assert_eq!(feed(&mut f, None, true, ms(60_000), ms(61_000)), [], "a position on no screen");
        assert_eq!(f.current(), BUILT_IN);
    }

    #[test]
    fn sustained_activity_on_another_screen_switches_after_exactly_the_debounce() {
        let mut f = Follower::new(BUILT_IN);
        connected(&mut f, &[BUILT_IN, EXTERNAL]);
        assert_eq!(feed(&mut f, Some(BUILT_IN), true, ms(0), ms(10_000)), []);
        // First seen on the external screen at 10 s: the switch comes at 12 s, not a poll before.
        assert_eq!(feed(&mut f, Some(EXTERNAL), true, ms(10_000), ms(15_000)), [(ms(12_000), EXTERNAL)]);
        assert_eq!(f.current(), EXTERNAL);
        // And back, under the same rule.
        assert_eq!(feed(&mut f, Some(BUILT_IN), true, ms(15_000), ms(20_000)), [(ms(17_000), BUILT_IN)]);
        assert_eq!(f.current(), BUILT_IN);
    }

    #[test]
    fn a_brief_crossing_and_coming_back_does_not_switch() {
        let mut f = Follower::new(BUILT_IN);
        connected(&mut f, &[BUILT_IN, EXTERNAL]);
        assert_eq!(feed(&mut f, Some(EXTERNAL), true, ms(0), ms(1_900)), []);
        assert_eq!(feed(&mut f, Some(BUILT_IN), true, ms(1_900), ms(2_000)), [], "back on the recorded screen for one poll");
        // The countdown starts over: 1.9 s more on the external screen is still not enough.
        assert_eq!(feed(&mut f, Some(EXTERNAL), true, ms(2_000), ms(3_900)), []);
        assert_eq!(f.current(), BUILT_IN);
    }

    #[test]
    fn a_pointer_resting_on_another_screen_pauses_the_countdown_without_resetting_it() {
        let mut f = Follower::new(BUILT_IN);
        connected(&mut f, &[BUILT_IN, EXTERNAL]);
        // Parked there without moving: no activity, however long.
        assert_eq!(feed(&mut f, Some(EXTERNAL), false, ms(0), ms(30_000)), []);
        // 1 s of movement (ten polls, each counting the 100 ms before it), a long rest (reading),
        // then the second it lacks.
        assert_eq!(feed(&mut f, Some(EXTERNAL), true, ms(30_000), ms(31_000)), []);
        assert_eq!(feed(&mut f, Some(EXTERNAL), false, ms(31_000), ms(41_000)), []);
        assert_eq!(feed(&mut f, Some(EXTERNAL), true, ms(41_000), ms(45_000)), [(ms(41_900), EXTERNAL)]);
    }

    #[test]
    fn a_stalled_poll_counts_as_one_step_at_most() {
        let mut f = Follower::new(BUILT_IN);
        connected(&mut f, &[BUILT_IN, EXTERNAL]);
        f.observe(Observation { at: ms(0), display: Some(EXTERNAL), moved: true });
        // Five seconds without observations, then a movement: only MAX_STEP of activity.
        assert_eq!(f.observe(Observation { at: ms(5_000), display: Some(EXTERNAL), moved: true }), None);
        let before = (DEBOUNCE - MAX_STEP).as_millis() as u64;
        assert_eq!(feed(&mut f, Some(EXTERNAL), true, ms(5_100), ms(5_000 + before)), []);
        assert_eq!(f.observe(Observation { at: ms(5_000 + before), display: Some(EXTERNAL), moved: true }), Some(EXTERNAL));
    }

    #[test]
    fn going_back_and_forth_near_an_edge_never_flickers() {
        let mut f = Follower::new(BUILT_IN);
        connected(&mut f, &[BUILT_IN, EXTERNAL]);
        let mut at = ms(0);
        for i in 0..200 {
            // 1.5 s on one side, 0.3 s on the other, a minute long.
            let (display, length) = if i % 2 == 0 { (EXTERNAL, 1_500) } else { (BUILT_IN, 300) };
            assert_eq!(feed(&mut f, Some(display), true, at, at + ms(length)), [], "flicker at {at:?}");
            at += ms(length);
        }
        assert_eq!(f.current(), BUILT_IN);
    }

    #[test]
    fn a_third_screen_restarts_the_countdown() {
        let mut f = Follower::new(BUILT_IN);
        connected(&mut f, &[BUILT_IN, EXTERNAL, THIRD]);
        assert_eq!(feed(&mut f, Some(EXTERNAL), true, ms(0), ms(1_500)), []);
        assert_eq!(feed(&mut f, Some(THIRD), true, ms(1_500), ms(3_000)), []);
        assert_eq!(feed(&mut f, Some(EXTERNAL), true, ms(3_000), ms(4_900)), []);
        assert_eq!(feed(&mut f, Some(EXTERNAL), true, ms(4_900), ms(5_100)), [(ms(5_000), EXTERNAL)]);
    }

    #[test]
    fn a_position_on_no_screen_neither_counts_nor_resets() {
        let mut f = Follower::new(BUILT_IN);
        connected(&mut f, &[BUILT_IN, EXTERNAL]);
        assert_eq!(feed(&mut f, Some(EXTERNAL), true, ms(0), ms(1_000)), []);
        assert_eq!(feed(&mut f, None, true, ms(1_000), ms(3_000)), []);
        // 0.9 s before the gap; the step after it counts one poll (100 ms): 2 s at 4 s.
        assert_eq!(feed(&mut f, Some(EXTERNAL), true, ms(3_000), ms(4_100)), [(ms(4_000), EXTERNAL)]);
    }

    #[test]
    fn the_recorded_screen_unplugged_falls_back_at_once_to_the_pointers_screen() {
        let mut f = Follower::new(EXTERNAL);
        connected(&mut f, &[BUILT_IN, EXTERNAL, THIRD]);
        feed(&mut f, Some(THIRD), false, ms(0), ms(500));
        assert_eq!(f.displays_changed(&[BUILT_IN, THIRD], ms(500)), Some(THIRD), "the pointer is on the third screen");
        assert_eq!(f.current(), THIRD);
        assert_eq!(f.displays_changed(&[BUILT_IN], ms(600)), Some(BUILT_IN), "the pointer's screen is gone too: the first one");
        assert_eq!(f.displays_changed(&[], ms(700)), None, "no screen at all: nothing to switch to");
        assert_eq!(f.current(), BUILT_IN);
    }

    #[test]
    fn a_screen_unplugged_during_its_countdown_is_forgotten() {
        let mut f = Follower::new(BUILT_IN);
        connected(&mut f, &[BUILT_IN, EXTERNAL]);
        assert_eq!(feed(&mut f, Some(EXTERNAL), true, ms(0), ms(1_500)), []);
        assert_eq!(f.displays_changed(&[BUILT_IN], ms(1_500)), None, "the recorded screen is still there");
        // Plugged back: its countdown starts over.
        assert_eq!(f.displays_changed(&[BUILT_IN, EXTERNAL], ms(1_600)), None);
        assert_eq!(feed(&mut f, Some(EXTERNAL), true, ms(1_600), ms(3_500)), []);
        assert_eq!(feed(&mut f, Some(EXTERNAL), true, ms(3_500), ms(3_700)), [(ms(3_600), EXTERNAL)]);
    }

    #[test]
    fn an_unknown_screen_is_followed_like_any_other() {
        // Plugged in after the last list of screens: the capture looks it up on the decision.
        let mut f = Follower::new(BUILT_IN);
        connected(&mut f, &[BUILT_IN]);
        assert_eq!(feed(&mut f, Some(7), true, ms(0), ms(2_100)), [(ms(2_000), 7)]);
        // A list of screens without it: it is gone, back to one that is there.
        assert_eq!(f.displays_changed(&[BUILT_IN], ms(2_100)), Some(BUILT_IN));
    }

    #[test]
    fn without_a_list_of_screens_the_pointer_is_still_followed() {
        let mut f = Follower::new(BUILT_IN);
        assert_eq!(feed(&mut f, Some(EXTERNAL), true, ms(0), ms(2_100)), [(ms(2_000), EXTERNAL)]);
    }

    #[test]
    fn a_failed_switch_goes_back_to_the_recorded_screen_and_waits_before_retrying() {
        let mut f = Follower::new(BUILT_IN);
        connected(&mut f, &[BUILT_IN, EXTERNAL]);
        assert_eq!(feed(&mut f, Some(EXTERNAL), true, ms(0), ms(2_100)), [(ms(2_000), EXTERNAL)]);
        f.failed(ms(2_000));
        assert_eq!(f.current(), BUILT_IN);
        // Nothing for RETRY_DELAY, then the countdown again, from the end of the quiet period.
        assert_eq!(feed(&mut f, Some(EXTERNAL), true, ms(2_100), ms(9_100)), [(ms(9_000), EXTERNAL)]);
    }

    #[test]
    fn a_failed_fallback_is_retried_while_the_recorded_screen_is_gone() {
        let mut f = Follower::new(EXTERNAL);
        connected(&mut f, &[BUILT_IN, EXTERNAL]);
        assert_eq!(f.displays_changed(&[BUILT_IN], ms(0)), Some(BUILT_IN));
        f.failed(ms(0));
        assert_eq!(f.current(), EXTERNAL, "still recording the unplugged screen, as far as the capture knows");
        // The pointer rests on the built-in screen: the fallback is retried after RETRY_DELAY.
        assert_eq!(feed(&mut f, Some(BUILT_IN), false, ms(100), ms(6_000)), [(ms(5_000), BUILT_IN)]);
    }
}
