//! Which screen a recording follows: the active screen, the one with the focus.
//!
//! macOS shows which screen is active with its menu bar: bright on the screen of the window being
//! used, greyed out on the others; clicking in a window on another screen makes that screen active.
//! The recording follows the same thing: the screen of the frontmost window on screen, when it
//! belongs to the frontmost app ([`focused_window`]), the screen its frame overlaps the most
//! ([`display_of`]). When the frontmost app has no window in front (a click on the desktop makes
//! Finder frontmost without bringing its windows forward; an app that lives in the menu bar has
//! none), the screen under the pointer stands for it ([`focused_display`]): the pointer is where
//! the user just clicked.
//!
//! [`Follower`] is a state machine with no clock and no system call: it is fed timestamped
//! [`Observation`]s of the active screen and the list of connected screens, and answers with a
//! decision ("switch to screen X") or nothing. The capture applies the decisions.
//!
//! The rule: the recording switches to another screen once the focus has stayed there for
//! [`FOCUS_DEBOUNCE`], counted from its first observation there.
//! - Seeing the focus on any other screen (back on the recorded one, or on a third) restarts the
//!   countdown: a quick visit to another screen never switches.
//! - An observation with no screen (the active screen could not be read) is ignored.
//!
//! Screens plugged or unplugged: a screen never declared connected is followed like any other (the
//! capture looks it up when the decision comes). When the list of screens no longer has the
//! recorded one, the machine decides, with no countdown, to fall back on the screen the focus was
//! last seen on, or else on the first connected one (the main screen). But a live switch cannot
//! save the stream: ScreenCaptureKit stops it as soon as its screen goes, before the capture's poll
//! sees the list change. The capture then opens a new stream on [`Follower::fallback`] (the same
//! choice), a few hundred milliseconds later, and says so with [`Follower::restarted`]. A switch the
//! capture could not apply ([`Follower::failed`]) brings the machine back to the screen still
//! recorded, and that screen is left aside until the list of screens changes.

use std::time::Duration;

/// A screen, by its CoreGraphics id (`CGDirectDisplayID`).
pub type DisplayId = u32;

/// How long the focus must stay on another screen before the recording follows it. One second:
/// macOS moves the focus at once, but a click on another screen and back (to drag a file, glance at
/// a message, dismiss a notification) or ⌘-Tab passing over apps should not make the video jump;
/// and one second later, the user has barely started doing something worth seeing there.
pub const FOCUS_DEBOUNCE: Duration = Duration::from_secs(1);

/// The active screen at a given time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Observation {
    /// Since any fixed origin (the start of the recording); never goes back.
    pub at: Duration,
    /// The active screen; `None` if it could not be read.
    pub display: Option<DisplayId>,
}

/// The screen the focus moved to, and since when.
#[derive(Clone, Copy, Debug)]
struct Candidate {
    display: DisplayId,
    since: Duration,
}

#[derive(Debug)]
pub struct Follower {
    current: DisplayId,
    /// The screen recorded before the last decision, to come back to if it fails.
    previous: DisplayId,
    candidate: Option<Candidate>,
    /// The last screen the focus was seen on.
    focus: Option<DisplayId>,
    /// The connected screens, once known.
    connected: Option<Vec<DisplayId>>,
    /// Screens the capture could not switch to, left aside until the list of screens changes.
    unavailable: Vec<DisplayId>,
}

impl Follower {
    /// Follows `initial`, the screen recorded at the start.
    pub fn new(initial: DisplayId) -> Follower {
        Follower { current: initial, previous: initial, candidate: None, focus: None, connected: None, unavailable: Vec::new() }
    }

    /// The screen being recorded.
    pub fn current(&self) -> DisplayId {
        self.current
    }

    /// Takes an observation of the active screen into account; returns the screen to switch to, if
    /// any.
    pub fn observe(&mut self, observation: Observation) -> Option<DisplayId> {
        let Observation { at, display } = observation;
        let display = display?;
        self.focus = Some(display);
        // The recorded screen was unplugged and the fallback failed: try another one.
        if self.connected.as_ref().is_some_and(|c| !c.contains(&self.current)) {
            return self.fall_back();
        }
        if display == self.current || self.unavailable.contains(&display) {
            self.candidate = None;
            return None;
        }
        let candidate = match self.candidate {
            Some(c) if c.display == display => c,
            _ => *self.candidate.insert(Candidate { display, since: at }),
        };
        if at.saturating_sub(candidate.since) >= FOCUS_DEBOUNCE {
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
    /// screen the focus was last seen on, else the first one (the main screen). Those in `avoid`
    /// (already tried in vain) come last but are not ruled out: the list of screens may be stale.
    /// Failed switches do not count (they may have failed only because the stream was dying), nor
    /// does the screen the machine thinks is recorded (it may have just been decided, as the stream
    /// was lost).
    pub fn fallback(&self, connected: &[DisplayId], avoid: &[DisplayId]) -> Option<DisplayId> {
        self.pick(connected, |d| !avoid.contains(d)).or_else(|| self.pick(connected, |_| true))
    }

    /// The capture restarted on `display` on its own (the recorded screen was lost).
    pub fn restarted(&mut self, display: DisplayId) {
        self.current = display;
        self.previous = display;
        self.candidate = None;
    }

    /// Among the `connected` screens that `fit`: the focus's, else the first one.
    fn pick(&self, connected: &[DisplayId], fits: impl Fn(&DisplayId) -> bool) -> Option<DisplayId> {
        self.focus.filter(|p| connected.contains(p) && fits(p)).or_else(|| connected.iter().copied().find(|d| fits(d)))
    }

    /// The recorded screen is gone: the focus's screen if it is connected, else the first one,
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

/// A rectangle in global screen coordinates, in points: CoreGraphics's, from the top-left corner
/// of the main screen, y going down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect { x, y, width, height }
    }
}

/// A window on screen, as macOS's window list describes it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    /// The process that owns it.
    pub pid: i32,
    /// 0 for normal windows; the menu bar, the Dock, menus, floating panels are above.
    pub layer: i64,
    /// 0 for a window that is there but invisible.
    pub alpha: f64,
    pub bounds: Rect,
}

/// Windows narrower or shorter than this, in points, are not the window being used: apps keep tiny
/// windows on screen for their own purposes.
pub const MIN_WINDOW_SIDE: f64 = 50.0;

/// The window that has the focus: the frontmost normal window on screen (visible, not tiny, on one
/// of the `displays`), in `windows` listed front to back, if it belongs to `app`, the frontmost
/// app. `None` if it belongs to another app: the frontmost app came to the front without bringing
/// its windows forward (a click on the desktop makes Finder frontmost and leaves its windows where
/// they are), or has none. With the frontmost app unknown, the frontmost normal window, whoever
/// owns it.
pub fn focused_window(windows: &[Window], app: Option<i32>, displays: &[(DisplayId, Rect)]) -> Option<Rect> {
    let frontmost = windows
        .iter()
        .find(|w| w.layer == 0 && w.alpha > 0.0 && w.bounds.width >= MIN_WINDOW_SIDE && w.bounds.height >= MIN_WINDOW_SIDE && display_of(w.bounds, displays).is_some())?;
    app.is_none_or(|app| frontmost.pid == app).then_some(frontmost.bounds)
}

/// The screen a window is on: the one it overlaps the most (the first listed on a tie); `None` if
/// it overlaps none.
pub fn display_of(window: Rect, displays: &[(DisplayId, Rect)]) -> Option<DisplayId> {
    let overlap = |d: &Rect| {
        let width = (window.x + window.width).min(d.x + d.width) - window.x.max(d.x);
        let height = (window.y + window.height).min(d.y + d.height) - window.y.max(d.y);
        if width > 0.0 && height > 0.0 { width * height } else { 0.0 }
    };
    let mut best: Option<(DisplayId, f64)> = None;
    for (id, rect) in displays {
        let area = overlap(rect);
        if area > best.map_or(0.0, |(_, a)| a) {
            best = Some((*id, area));
        }
    }
    best.map(|(id, _)| id)
}

/// The active screen: the screen of the [`focused_window`], else `under_pointer`, the screen under
/// the pointer (when the frontmost app has no window in front).
pub fn focused_display(windows: &[Window], app: Option<i32>, displays: &[(DisplayId, Rect)], under_pointer: Option<DisplayId>) -> Option<DisplayId> {
    focused_window(windows, app, displays).and_then(|w| display_of(w, displays)).or(under_pointer)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUILT_IN: DisplayId = 1;
    const EXTERNAL: DisplayId = 2;
    const THIRD: DisplayId = 3;
    /// The capture's poll interval.
    const POLL: Duration = Duration::from_millis(200);

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Feeds one observation every [`POLL`] from `from` (included) to `to` (excluded), on
    /// `display`; returns the decisions with their time.
    fn feed(f: &mut Follower, display: Option<DisplayId>, from: Duration, to: Duration) -> Vec<(Duration, DisplayId)> {
        let mut decisions = Vec::new();
        let mut at = from;
        while at < to {
            if let Some(d) = f.observe(Observation { at, display }) {
                decisions.push((at, d));
            }
            at += POLL;
        }
        decisions
    }

    fn observe(f: &mut Follower, at: Duration, display: DisplayId) -> Option<DisplayId> {
        f.observe(Observation { at, display: Some(display) })
    }

    #[test]
    fn a_single_screen_never_switches() {
        let mut f = Follower::new(BUILT_IN);
        assert_eq!(f.displays_changed(&[BUILT_IN]), None);
        assert_eq!(feed(&mut f, Some(BUILT_IN), ms(0), ms(60_000)), []);
        assert_eq!(feed(&mut f, None, ms(60_000), ms(61_000)), [], "the active screen unknown");
        assert_eq!(f.current(), BUILT_IN);
    }

    #[test]
    fn focus_staying_on_another_screen_switches_after_exactly_the_debounce() {
        let mut f = Follower::new(BUILT_IN);
        f.displays_changed(&[BUILT_IN, EXTERNAL]);
        assert_eq!(feed(&mut f, Some(BUILT_IN), ms(0), ms(10_000)), []);
        // First seen on the external screen at 10 s: the switch comes at 11 s, not a poll before.
        assert_eq!(feed(&mut f, Some(EXTERNAL), ms(10_000), ms(15_000)), [(ms(11_000), EXTERNAL)]);
        assert_eq!(f.current(), EXTERNAL);
        // And back, under the same rule.
        assert_eq!(feed(&mut f, Some(BUILT_IN), ms(15_000), ms(20_000)), [(ms(16_000), BUILT_IN)]);
        assert_eq!(f.current(), BUILT_IN);
    }

    #[test]
    fn focus_coming_back_before_the_debounce_cancels_the_switch() {
        let mut f = Follower::new(BUILT_IN);
        f.displays_changed(&[BUILT_IN, EXTERNAL]);
        assert_eq!(feed(&mut f, Some(EXTERNAL), ms(0), ms(800)), []);
        assert_eq!(feed(&mut f, Some(BUILT_IN), ms(800), ms(1_000)), [], "back on the recorded screen for one poll");
        // The countdown starts over: 0.8 s more on the external screen is still not enough.
        assert_eq!(feed(&mut f, Some(EXTERNAL), ms(1_000), ms(1_800)), []);
        assert_eq!(f.current(), BUILT_IN);
        assert_eq!(feed(&mut f, Some(EXTERNAL), ms(1_800), ms(2_200)), [(ms(2_000), EXTERNAL)]);
    }

    #[test]
    fn going_back_and_forth_between_screens_never_flickers() {
        let mut f = Follower::new(BUILT_IN);
        f.displays_changed(&[BUILT_IN, EXTERNAL]);
        let mut at = ms(0);
        for i in 0..100 {
            // 0.8 s on one side, 0.2 s on the other, over a minute and a half.
            let (display, length) = if i % 2 == 0 { (EXTERNAL, 800) } else { (BUILT_IN, 200) };
            assert_eq!(feed(&mut f, Some(display), at, at + ms(length)), [], "flicker at {at:?}");
            at += ms(length);
        }
        assert_eq!(f.current(), BUILT_IN);
    }

    #[test]
    fn a_third_screen_restarts_the_countdown() {
        let mut f = Follower::new(BUILT_IN);
        f.displays_changed(&[BUILT_IN, EXTERNAL, THIRD]);
        assert_eq!(feed(&mut f, Some(EXTERNAL), ms(0), ms(800)), []);
        assert_eq!(feed(&mut f, Some(THIRD), ms(800), ms(1_600)), []);
        assert_eq!(feed(&mut f, Some(EXTERNAL), ms(1_600), ms(2_600)), []);
        assert_eq!(feed(&mut f, Some(EXTERNAL), ms(2_600), ms(2_800)), [(ms(2_600), EXTERNAL)]);
    }

    #[test]
    fn an_unknown_active_screen_neither_restarts_nor_stops_the_countdown() {
        let mut f = Follower::new(BUILT_IN);
        f.displays_changed(&[BUILT_IN, EXTERNAL]);
        assert_eq!(feed(&mut f, Some(EXTERNAL), ms(0), ms(400)), []);
        assert_eq!(feed(&mut f, None, ms(400), ms(800)), []);
        // Counted from the first observation on the external screen, gap included.
        assert_eq!(feed(&mut f, Some(EXTERNAL), ms(800), ms(1_400)), [(ms(1_000), EXTERNAL)]);
    }

    #[test]
    fn the_recorded_screen_unplugged_falls_back_at_once_to_the_focused_screen() {
        let mut f = Follower::new(EXTERNAL);
        f.displays_changed(&[BUILT_IN, EXTERNAL, THIRD]);
        feed(&mut f, Some(THIRD), ms(0), ms(400));
        assert_eq!(f.displays_changed(&[BUILT_IN, THIRD]), Some(THIRD), "the focus is on the third screen");
        assert_eq!(f.current(), THIRD);
        assert_eq!(f.displays_changed(&[BUILT_IN]), Some(BUILT_IN), "the focused screen is gone too: the first one");
        assert_eq!(f.displays_changed(&[]), None, "no screen at all: nothing to switch to");
        assert_eq!(f.current(), BUILT_IN);
    }

    #[test]
    fn the_recorded_screen_unplugged_while_it_has_the_focus_falls_back_on_the_main_screen() {
        let mut f = Follower::new(EXTERNAL);
        f.displays_changed(&[BUILT_IN, EXTERNAL]);
        feed(&mut f, Some(EXTERNAL), ms(0), ms(400));
        assert_eq!(f.displays_changed(&[BUILT_IN]), Some(BUILT_IN));
    }

    #[test]
    fn a_screen_unplugged_during_its_countdown_is_forgotten() {
        let mut f = Follower::new(BUILT_IN);
        f.displays_changed(&[BUILT_IN, EXTERNAL]);
        assert_eq!(feed(&mut f, Some(EXTERNAL), ms(0), ms(800)), []);
        assert_eq!(f.displays_changed(&[BUILT_IN]), None, "the recorded screen is still there");
        // Plugged back: its countdown starts over.
        assert_eq!(f.displays_changed(&[BUILT_IN, EXTERNAL]), None);
        assert_eq!(feed(&mut f, Some(EXTERNAL), ms(1_000), ms(2_000)), []);
        assert_eq!(feed(&mut f, Some(EXTERNAL), ms(2_000), ms(2_200)), [(ms(2_000), EXTERNAL)]);
    }

    #[test]
    fn an_unknown_screen_is_followed_like_any_other() {
        // Plugged in after the last list of screens: the capture looks it up on the decision.
        let mut f = Follower::new(BUILT_IN);
        f.displays_changed(&[BUILT_IN]);
        assert_eq!(feed(&mut f, Some(7), ms(0), ms(1_200)), [(ms(1_000), 7)]);
        // A list of screens without it: it is gone, back to one that is there.
        assert_eq!(f.displays_changed(&[BUILT_IN]), Some(BUILT_IN));
    }

    #[test]
    fn without_a_list_of_screens_the_focus_is_still_followed() {
        let mut f = Follower::new(BUILT_IN);
        assert_eq!(feed(&mut f, Some(EXTERNAL), ms(0), ms(1_200)), [(ms(1_000), EXTERNAL)]);
    }

    #[test]
    fn a_screen_that_cannot_be_switched_to_is_left_aside_until_the_screens_change() {
        let mut f = Follower::new(BUILT_IN);
        f.displays_changed(&[BUILT_IN, EXTERNAL]);
        assert_eq!(feed(&mut f, Some(EXTERNAL), ms(0), ms(1_200)), [(ms(1_000), EXTERNAL)]);
        f.failed();
        assert_eq!(f.current(), BUILT_IN);
        // No retry (and no new failure to log), however long the focus stays there.
        assert_eq!(feed(&mut f, Some(EXTERNAL), ms(1_200), ms(60_000)), []);
        // A screen plugged or unplugged: it is tried again, after a new countdown.
        assert_eq!(f.displays_changed(&[BUILT_IN, EXTERNAL, THIRD]), None);
        assert_eq!(feed(&mut f, Some(EXTERNAL), ms(60_000), ms(61_200)), [(ms(61_000), EXTERNAL)]);
    }

    #[test]
    fn a_failed_fallback_tries_the_next_screen_then_gives_up() {
        let mut f = Follower::new(EXTERNAL);
        f.displays_changed(&[BUILT_IN, EXTERNAL, THIRD]);
        observe(&mut f, ms(0), THIRD);
        assert_eq!(f.displays_changed(&[BUILT_IN, THIRD]), Some(THIRD));
        f.failed();
        assert_eq!(f.current(), EXTERNAL, "still recording the unplugged screen, as far as the capture knows");
        assert_eq!(observe(&mut f, ms(200), THIRD), Some(BUILT_IN), "the focused screen failed: the next one");
        f.failed();
        assert_eq!(feed(&mut f, Some(THIRD), ms(400), ms(10_000)), [], "every screen failed: wait for the list to change");
    }

    #[test]
    fn the_screen_to_restart_on_is_the_focused_one_else_the_first_one() {
        let mut f = Follower::new(EXTERNAL);
        f.displays_changed(&[BUILT_IN, EXTERNAL, THIRD]);
        observe(&mut f, ms(0), THIRD);
        assert_eq!(f.fallback(&[BUILT_IN, THIRD], &[]), Some(THIRD), "the focused screen");
        // The focus was on the lost screen: the first one (the main screen).
        observe(&mut f, ms(200), EXTERNAL);
        assert_eq!(f.fallback(&[BUILT_IN, THIRD], &[]), Some(BUILT_IN));
        assert_eq!(f.fallback(&[], &[]), None, "no screen at all");
    }

    #[test]
    fn the_restart_does_not_rule_out_the_screen_the_machine_thinks_is_recorded() {
        // The poll saw the followed screen go and decided to fall back on the built-in one just as
        // ScreenCaptureKit stopped the stream: the built-in screen is still the one to restart on.
        let mut f = Follower::new(BUILT_IN);
        f.displays_changed(&[BUILT_IN, EXTERNAL, 10]);
        assert_eq!(feed(&mut f, Some(10), ms(0), ms(1_200)), [(ms(1_000), 10)]);
        assert_eq!(f.displays_changed(&[BUILT_IN, EXTERNAL]), Some(BUILT_IN));
        assert_eq!(f.fallback(&[BUILT_IN, EXTERNAL], &[]), Some(BUILT_IN));
    }

    #[test]
    fn the_restart_ignores_failed_switches_and_tries_other_screens_first_but_rules_none_out() {
        let mut f = Follower::new(BUILT_IN);
        f.displays_changed(&[BUILT_IN, EXTERNAL, THIRD]);
        assert_eq!(feed(&mut f, Some(EXTERNAL), ms(0), ms(1_200)), [(ms(1_000), EXTERNAL)]);
        f.failed();
        // The built-in screen is lost while the focus is on the external one. Switching to it
        // failed, but maybe only because the stream was dying: the focused screen all the same.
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
        assert_eq!(feed(&mut f, Some(THIRD), ms(0), ms(800)), []);
        f.restarted(BUILT_IN);
        assert_eq!(f.current(), BUILT_IN);
        assert_eq!(f.displays_changed(&[BUILT_IN, THIRD]), None, "the lost screen leaving the list changes nothing");
        // The countdown on the third screen starts over.
        assert_eq!(feed(&mut f, Some(THIRD), ms(800), ms(1_800)), []);
        assert_eq!(feed(&mut f, Some(THIRD), ms(1_800), ms(2_000)), [(ms(1_800), THIRD)]);
        // And a failure afterwards goes back to the screen of the restart.
        f.failed();
        assert_eq!(f.current(), BUILT_IN);
    }

    // The window list and the screens: the built-in screen (main, 1512 × 982 points) with an
    // external one on its right (2560 × 1440 points, top-aligned) and a third on its left, lower.
    const SCREENS: [(DisplayId, Rect); 3] = [
        (BUILT_IN, Rect { x: 0.0, y: 0.0, width: 1512.0, height: 982.0 }),
        (EXTERNAL, Rect { x: 1512.0, y: 0.0, width: 2560.0, height: 1440.0 }),
        (THIRD, Rect { x: -1280.0, y: 200.0, width: 1280.0, height: 1024.0 }),
    ];
    const FINDER: i32 = 400;
    const EDITOR: i32 = 500;
    const BROWSER: i32 = 600;

    fn window(pid: i32, x: f64, y: f64, width: f64, height: f64) -> Window {
        Window { pid, layer: 0, alpha: 1.0, bounds: Rect::new(x, y, width, height) }
    }

    #[test]
    fn the_focused_window_is_the_frontmost_normal_window_when_the_frontmost_app_owns_it() {
        let browser = window(BROWSER, 0.0, 33.0, 1512.0, 949.0);
        let windows = [
            // The menu bar and a menu (high layers), a floating palette, then the windows.
            Window { pid: 0, layer: 24, alpha: 1.0, bounds: Rect::new(0.0, 0.0, 1512.0, 33.0) },
            Window { pid: EDITOR, layer: 101, alpha: 1.0, bounds: Rect::new(1700.0, 30.0, 220.0, 300.0) },
            Window { pid: BROWSER, layer: 3, alpha: 1.0, bounds: Rect::new(100.0, 100.0, 300.0, 300.0) },
            browser,
            window(EDITOR, 1600.0, 100.0, 1200.0, 800.0),
            window(BROWSER, 1700.0, 100.0, 800.0, 600.0),
        ];
        assert_eq!(focused_window(&windows, Some(BROWSER), &SCREENS), Some(browser.bounds));
    }

    #[test]
    fn a_frontmost_app_whose_windows_are_behind_another_apps_has_no_focused_window() {
        // A click on the desktop of the external screen: Finder comes to the front without bringing
        // its window forward, buried behind the browser on the built-in screen. The pointer decides.
        let windows = [window(BROWSER, 0.0, 33.0, 1512.0, 949.0), window(FINDER, 100.0, 100.0, 900.0, 500.0)];
        assert_eq!(focused_window(&windows, Some(FINDER), &SCREENS), None);
        assert_eq!(focused_display(&windows, Some(FINDER), &SCREENS, Some(EXTERNAL)), Some(EXTERNAL));
        // Only a sliver of it left at the bottom of the screen ("click wallpaper to reveal desktop"
        // moved the windows aside), behind the browser: the same.
        let windows = [window(BROWSER, 1600.0, 100.0, 1200.0, 800.0), window(FINDER, 100.0, 970.0, 900.0, 500.0)];
        assert_eq!(focused_display(&windows, Some(FINDER), &SCREENS, Some(EXTERNAL)), Some(EXTERNAL));
    }

    #[test]
    fn a_frontmost_app_whose_window_is_on_top_has_the_focused_window() {
        // Finder brought forward with its window (a click in it, ⌘-Tab).
        let finder = window(FINDER, 100.0, 100.0, 900.0, 500.0);
        let windows = [finder, window(BROWSER, 0.0, 33.0, 1512.0, 949.0)];
        assert_eq!(focused_window(&windows, Some(FINDER), &SCREENS), Some(finder.bounds));
        assert_eq!(focused_display(&windows, Some(FINDER), &SCREENS, Some(EXTERNAL)), Some(BUILT_IN));
    }

    #[test]
    fn invisible_tiny_and_off_screen_windows_are_not_the_focused_one() {
        let windows = [
            Window { pid: EDITOR, layer: 0, alpha: 0.0, bounds: Rect::new(0.0, 0.0, 800.0, 600.0) },
            window(BROWSER, 10.0, 10.0, 1.0, 1.0),
            window(BROWSER, 10.0, 10.0, 400.0, 20.0),
            window(BROWSER, 0.0, 0.0, 0.0, 0.0),
            // On no screen (kept off screen, or on a screen just unplugged).
            window(BROWSER, 9000.0, 0.0, 800.0, 600.0),
            window(EDITOR, 1600.0, 100.0, 300.0, 200.0),
        ];
        assert_eq!(focused_window(&windows, Some(EDITOR), &SCREENS), Some(windows[5].bounds));
    }

    #[test]
    fn an_app_without_a_window_has_no_focused_window() {
        // Finder frontmost after a click on the desktop (its desktop is left out of the list).
        let windows = [window(EDITOR, 1600.0, 100.0, 1200.0, 800.0)];
        assert_eq!(focused_window(&windows, Some(FINDER), &SCREENS), None);
        assert_eq!(focused_window(&[], Some(FINDER), &SCREENS), None);
    }

    #[test]
    fn with_the_frontmost_app_unknown_the_frontmost_normal_window_has_the_focus() {
        let windows = [
            Window { pid: 0, layer: 24, alpha: 1.0, bounds: Rect::new(0.0, 0.0, 1512.0, 33.0) },
            window(BROWSER, 10.0, 10.0, 5.0, 5.0),
            window(FINDER, 9000.0, 0.0, 800.0, 600.0),
            window(EDITOR, 1600.0, 100.0, 1200.0, 800.0),
        ];
        assert_eq!(focused_window(&windows, None, &SCREENS), Some(windows[3].bounds));
        assert_eq!(focused_window(&windows[..3], None, &SCREENS), None);
    }

    #[test]
    fn a_window_is_on_the_screen_it_overlaps_the_most() {
        assert_eq!(display_of(Rect::new(100.0, 100.0, 800.0, 600.0), &SCREENS), Some(BUILT_IN));
        assert_eq!(display_of(Rect::new(2000.0, 500.0, 800.0, 600.0), &SCREENS), Some(EXTERNAL));
        assert_eq!(display_of(Rect::new(-1000.0, 300.0, 800.0, 600.0), &SCREENS), Some(THIRD), "left of the main screen");
        // Across two screens: more on the external one (700 points wide there, 300 on the built-in).
        assert_eq!(display_of(Rect::new(1212.0, 100.0, 1000.0, 600.0), &SCREENS), Some(EXTERNAL));
        assert_eq!(display_of(Rect::new(812.0, 100.0, 1000.0, 600.0), &SCREENS), Some(BUILT_IN));
        // Mostly below the built-in screen's bottom, where only the external one goes: the area
        // counts, not the width.
        assert_eq!(display_of(Rect::new(1112.0, 900.0, 1000.0, 400.0), &SCREENS), Some(EXTERNAL));
    }

    #[test]
    fn a_window_across_two_screens_equally_is_on_the_first_listed() {
        assert_eq!(display_of(Rect::new(1012.0, 100.0, 1000.0, 600.0), &SCREENS), Some(BUILT_IN));
    }

    #[test]
    fn a_window_on_no_screen_is_on_none() {
        assert_eq!(display_of(Rect::new(5000.0, 0.0, 800.0, 600.0), &SCREENS), None);
        assert_eq!(display_of(Rect::new(-1280.0, 0.0, 1280.0, 200.0), &SCREENS), None, "touching an edge is not overlapping");
        assert_eq!(display_of(Rect::new(100.0, 100.0, 800.0, 600.0), &[]), None);
    }

    #[test]
    fn the_active_screen_is_the_focused_windows_else_the_pointers() {
        let windows = [window(FINDER, 9000.0, 0.0, 800.0, 600.0), window(EDITOR, 1600.0, 100.0, 1200.0, 800.0), window(BROWSER, -1000.0, 300.0, 800.0, 600.0)];
        assert_eq!(focused_display(&windows, Some(EDITOR), &SCREENS, Some(BUILT_IN)), Some(EXTERNAL));
        assert_eq!(focused_display(&windows, None, &SCREENS, Some(BUILT_IN)), Some(EXTERNAL));
        // Its window behind another app's: the pointer's screen.
        assert_eq!(focused_display(&windows, Some(BROWSER), &SCREENS, Some(BUILT_IN)), Some(BUILT_IN));
        // No window: the pointer's screen.
        assert_eq!(focused_display(&windows, Some(42), &SCREENS, Some(BUILT_IN)), Some(BUILT_IN));
        assert_eq!(focused_display(&windows, Some(42), &SCREENS, None), None);
        // Its window on no screen (being moved off a screen just unplugged): the pointer's screen.
        assert_eq!(focused_display(&windows, Some(FINDER), &SCREENS, Some(THIRD)), Some(THIRD));
    }
}
