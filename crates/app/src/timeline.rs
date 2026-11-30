//! The timeline: topics, one track per speaker, decisions and markers, playhead.
//! Dragging over the tracks moves playback; clicking a topic jumps to it. ⌘ (or Ctrl) + wheel
//! and a pinch zoom it around the pointer, a horizontal swipe or Shift + wheel then pan it, and
//! ⌘0 (also in the « Présentation » menu) or a double click on the ruler show the whole meeting
//! again (`viewport.rs`).

use rune::{Cx, El, MagnifyEvent, Phase, Spring, Tx, WheelEvent, col, el, row, text};
use rune_kit::Kit;

use greffier_core::Meeting;
use crate::viewport::{self, Swipe};
use crate::ui::{self, dot, spk_color, tnum};
use crate::App;

const LABEL_W: f32 = 112.0;
const CHAPTER_H: f32 = 24.0;
const TRACK_H: f32 = 16.0;
const EVENTS_H: f32 = 16.0;
const GAP: f32 = 6.0;
/// The column of the speaker dots and the decisions' diamond, before the names.
const MARK_W: f32 = 8.0;
const PAD: f32 = 14.0;
/// The box a ruler label is centred in, zoomed in: wider than any label.
const TICK_BOX: f32 = 80.0;
/// Points of ⌘ + wheel per e-fold of zoom; a notch counts for at most 30 of them.
const WHEEL_ZOOM: f32 = 100.0;

/// A meeting's length on the timeline.
fn length(m: &Meeting) -> f64 {
    m.duration.max(1.0)
}

impl App {
    fn timeline_length(&self) -> f64 {
        self.meeting().map_or(1.0, length)
    }
    /// Zooms the timeline in by `factor` (out below 1) around `x`, in a band `w` points wide;
    /// from outside the band, around the playhead or the middle (`Viewport::anchor`).
    pub fn zoom_timeline(&mut self, factor: f64, x: f32, w: f32) {
        let len = self.timeline_length();
        let x = self.timeline.anchor(x, self.pos, len, w);
        self.timeline.zoom_at(factor, x, len, w);
    }
    /// Moves the timeline's content `dx` points right, in a band `w` points wide.
    pub fn pan_timeline(&mut self, dx: f32, w: f32) {
        let len = self.timeline_length();
        self.timeline.pan(dx, len, w);
    }
    /// Shows the whole meeting again.
    pub fn reset_timeline(&mut self) {
        self.timeline.reset();
    }
    /// Whether the timeline shows less than the whole meeting.
    pub fn timeline_zoomed(&self) -> bool {
        !self.timeline.is_full(self.timeline_length())
    }
    /// Brings instant `t` into the timeline's view (a seek elsewhere than on the timeline).
    pub(crate) fn reveal_on_timeline(&mut self, t: f64) {
        let len = self.timeline_length();
        self.timeline.reveal(t, len);
    }
    /// Playback moved from `from` to the current position: the timeline pages along when the
    /// playhead leaves its view, unless the user is dragging it. True when the view moved.
    pub(crate) fn follow_on_timeline(&mut self, from: f64) -> bool {
        if self.scrubbing {
            return false;
        }
        let (len, before) = (self.timeline_length(), self.timeline);
        self.timeline.follow(from, self.pos, len);
        self.timeline != before
    }

    /// ⌘ or Ctrl + wheel zooms; once zoomed, a horizontal swipe or Shift + wheel pans, a swipe
    /// keeping on to its end (`Swipe`). A plain vertical wheel is left to the page, which
    /// scrolls.
    fn timeline_wheel(&mut self, ev: WheelEvent, w: f32, tx: &mut Tx) -> bool {
        if ev.mods.cmd || ev.mods.ctrl {
            let dy = ev.dy.clamp(-30.0, 30.0);
            self.zoom_timeline(f64::from((dy / WHEEL_ZOOM).exp()), ev.x - PAD - LABEL_W, w);
            tx.instant();
            return true;
        }
        if !self.timeline_zoomed() {
            self.timeline_swipe = Swipe::default();
            return false;
        }
        let Some(dx) = self.timeline_swipe.pan(&ev, self.clock) else { return false };
        self.pan_timeline(dx, w);
        tx.instant();
        true
    }
}

pub fn view(s: &App, m: &Meeting, k: &Kit, cx: &mut Cx<App>) -> El {
    let w = cx.layout_size("tl-area").map_or(560.0, |v| v[0]).max(100.0);
    let d = length(m);
    let v = s.timeline;
    let zoomed = !v.is_full(d);
    let x = move |t: f64| v.x(t, d, w);
    // What lies `margin` points or less outside the band is still drawn; the rest is skipped.
    let visible = move |t0: f64, t1: f64, margin: f32| x(t1) >= -margin && x(t0) <= w + margin;
    // Zoomed in, the band crops what overflows it; the whole meeting draws as before.
    let crop = move |e: El, radius: f32| if zoomed { e.clip_rounded(radius) } else { e };
    let label = |e: El| row().w(LABEL_W).h_full().pr(10.0).gap(6.0).center_y().child(e);
    let faint = k.c.text_faint;

    // Topics
    let current_topic = m.topic_at(s.pos);
    let mut chapters = el().key("tl-area").h(CHAPTER_H).grow(1.0).min_w(0.0);
    for (i, tp) in m.topics.iter().enumerate() {
        let end = m.topics.get(i + 1).map_or(m.duration, |n| n.start);
        if !visible(tp.start, end, 0.0) {
            continue;
        }
        // A topic that starts or ends out of view keeps its chip, and its title, on the band;
        // a sliver of one at an edge is left out.
        let (x0, x1) = (x(tp.start).max(-1.0), x(end).min(w + 1.0));
        let cut = x(tp.start) < 0.0 || x(end) > w;
        if cut && x1 - x0 < 8.0 {
            continue;
        }
        let on = current_topic == Some(i);
        let start = tp.start;
        chapters = chapters.child(
            row()
                .key(format!("ch{i}"))
                .absolute(x0 + 1.0, 0.0)
                .size((x1 - x0 - 2.0).max(2.0), CHAPTER_H)
                .px(6.0)
                .center_y()
                .radius(5.0)
                .fill(if on { k.c.text_accent.alpha(0.18) } else { k.c.layer_02 })
                .hover(k.c.hover)
                .cursor(rune::Cursor::Pointer)
                .help(format!("{} · {}", ui::ts(tp.start), tp.title))
                .child(text(tp.title.clone()).font(k.ty.text_xsmall_medium).color(if on { k.c.text_accent } else { k.c.text_muted }).truncate().min_w(0.0))
                .on_press(move |s: &mut App| s.seek_and_play(start)),
        );
    }
    let chapters = crop(chapters, 5.0);
    let chapters_row = row().w_full().h(CHAPTER_H).child(label(text("Sujets").font(k.ty.small).color(faint))).child(chapters);

    // Speaker tracks
    let active: Vec<usize> = (0..m.speakers.len()).filter(|&i| m.speakers[i].merged_into.is_none()).collect();
    let mut tracks = col().key("tl-tracks").w_full().gap(GAP);
    for &si in &active {
        let spk = &m.speakers[si];
        let c = spk_color(spk.tint);
        let mut lane = el().h(TRACK_H).grow(1.0).min_w(0.0).radius(4.0).fill(k.c.hover);
        for (ui_, u) in m.utterances.iter().enumerate() {
            if m.displayed_speaker(u.speaker) != si || !visible(u.start, u.end, 2.0) {
                continue;
            }
            let on = s.current == Some(ui_);
            let (x0, x1) = (x(u.start).max(-2.0), x(u.end).min(w + 2.0));
            lane = lane.child(
                el().absolute(x0, 3.0)
                    .size((x1 - x0).max(1.5), TRACK_H - 6.0)
                    .radius(2.0)
                    .fill(if on { c } else { c.alpha(0.75) }),
            );
        }
        let lane = crop(lane, 4.0);
        let name = text(spk.display_name()).font(k.ty.small_medium).color(if spk.name.is_some() { k.c.text_base } else { k.c.text_muted }).truncate().min_w(0.0);
        tracks = tracks.child(row().key(format!("lane{si}")).w_full().h(TRACK_H).child(label(dot(c, MARK_W)).child(name)).child(lane));
    }

    // Decisions and markers
    let mut events = el().h(EVENTS_H).grow(1.0).min_w(0.0);
    for (i, dcs) in m.decisions.iter().enumerate() {
        let at = dcs.instant;
        if !visible(at, at, 8.0) {
            continue;
        }
        events = events.child(
            el().key(format!("dec{i}"))
                .absolute(x(at) - 5.0, 3.0)
                .size(10.0, 10.0)
                .radius(2.0)
                .rotate(std::f32::consts::FRAC_PI_4)
                .fill(k.c.warning.icon)
                .cursor(rune::Cursor::Pointer)
                .help(format!("Décision · {} · {}", ui::ts(at), dcs.text))
                .on_press(move |s: &mut App| s.seek_and_play(at)),
        );
    }
    for (i, mk) in m.markers.iter().enumerate() {
        let at = mk.instant;
        if !visible(at, at, 8.0) {
            continue;
        }
        events = events.child(
            col().key(format!("mk{i}"))
                .absolute(x(at) - 1.0, 0.0)
                .size(10.0, EVENTS_H)
                .cursor(rune::Cursor::Pointer)
                .help(format!("Repère · {} · {}", ui::ts(at), mk.label))
                .child(el().size(2.0, EVENTS_H).fill(k.c.text_accent))
                .on_press(move |s: &mut App| s.seek_and_play(at)),
        );
    }
    // The diamond takes the speaker dots' column, so « Décisions » starts on the names' line.
    let diamond = row().size(MARK_W, MARK_W).center()
        .child(el().size(7.0, 7.0).radius(1.5).rotate(std::f32::consts::FRAC_PI_4).fill(k.c.warning.icon));
    let legend = label(diamond).child(text("Décisions").font(k.ty.small).color(faint));
    tracks = tracks.child(row().w_full().h(EVENTS_H).child(legend).child(crop(events, 0.0)));

    // Ticks: minutes, or seconds once zoomed far enough in (`Viewport::ticks`).
    let (step, ticks) = v.ticks(d, w);
    let mut ruler = el().h(14.0).grow(1.0).min_w(0.0);
    for (i, t) in ticks.into_iter().enumerate() {
        let label = text(viewport::label(t, step)).font(tnum(k.ty.text_xsmall)).color(faint);
        ruler = ruler.child(if zoomed {
            // Centred on its instant, whole on the band.
            row().key(format!("tick{i}")).absolute(x(t) - TICK_BOX / 2.0, 0.0).size(TICK_BOX, 14.0).center().child(label)
        } else {
            label.absolute(x(t) - 12.0, 0.0)
        });
    }
    // A double click on the ruler shows the whole meeting again.
    let mut ruler_row = row().key("tl-ruler").w_full().h(14.0).child(el().w(LABEL_W)).child(crop(ruler, 0.0)).on_double_press(|s: &mut App| s.reset_timeline());
    if zoomed {
        ruler_row = ruler_row.help("Double-cliquer pour revoir toute la réunion (⌘0)");
    }

    // Playhead, above the tracks
    let rows = active.len() as f32 + 1.0;
    let tracks_h = rows * TRACK_H + (rows - 1.0) * GAP;
    let mut tracks = tracks;
    if visible(s.pos, s.pos, 1.0) {
        tracks = tracks.child(
            el().key("playhead")
                .absolute(LABEL_W + x(s.pos) - 1.0, -4.0)
                .size(2.0, tracks_h + 8.0)
                .radius(1.0)
                .fill(k.c.text_base)
                .motion(Spring::new(0.12, 0.0))
                .inert(),
        );
    }
    let tracks = tracks
        .cursor(rune::Cursor::Pointer)
        .on_drag(move |s: &mut App, drag, _| {
            // The instant under the pointer, in the stretch of the meeting the band shows.
            let band = (drag.w - LABEL_W).max(1.0);
            let at = s.timeline.time((drag.x - LABEL_W).clamp(0.0, band), s.timeline_length(), band);
            s.scrubbing = drag.phase != Phase::Up;
            s.seek(at);
        });

    col()
        .key("timeline")
        .w_full()
        .gap(8.0)
        .padding(PAD)
        .radius(k.radius.lg)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_muted)
        .child(chapters_row)
        .child(tracks)
        .child(ruler_row)
        .on_wheel(move |s: &mut App, ev, tx| s.timeline_wheel(ev, w, tx))
        .on_magnify(move |s: &mut App, ev: MagnifyEvent, tx| {
            s.zoom_timeline(f64::from(1.0 + ev.delta).max(0.01), ev.x - PAD - LABEL_W, w);
            tx.instant();
            true
        })
        // A two-finger double tap shows the whole meeting again.
        .on_smart_magnify(|s: &mut App, _, _, tx| {
            if !s.timeline_zoomed() {
                return false;
            }
            s.reset_timeline();
            tx.instant();
            true
        })
}

