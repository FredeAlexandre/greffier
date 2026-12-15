//! Sidebar: record button, navigation, recordings by section, right-click menu.
//!
//! The sidebar stays short whatever the number of recordings (issue #84): it lists what is alive,
//! and the long tail waits in « Plus tôt » by month, behind ⌘K and the command line. Each recording
//! is listed once, in the first of: « Épinglées » (the pin, the only state stored, in the sheet),
//! « À revoir » (waiting for the user), its period in the window (« Aujourd'hui » to « Semaine
//! dernière »), or its month in « Plus tôt ». Everything but the pin is derived from the date and
//! the status. Which sections and months are collapsed is remembered ([`Folds`]).

use std::collections::BTreeMap;

use rune::{Color, El, col, el, row, text};
use rune_kit::shell::{INDENT, RowStatus, Sidebar, SidebarHeader, SidebarRow};
use rune_kit::{Kit, MenuItem, Spinner, context_menu};

use greffier_core::{Command, DateTime, Recording, RecordingId, Stage, Status};

use crate::ui::{self, glyph, red, tnum};
use crate::{App, Page, Tab, redo, trim};

/// The sidebar's sections, from the most recent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Period {
    Today,
    Yesterday,
    /// Since Monday, before yesterday.
    ThisWeek,
    LastWeek,
    Earlier,
}

impl Period {
    pub const ALL: [Period; 5] = [Period::Today, Period::Yesterday, Period::ThisWeek, Period::LastWeek, Period::Earlier];
}

/// The section of a recording that started on `start`, seen from `today`. Weeks start on Monday;
/// yesterday is « Hier » even when it was last week's Sunday.
pub fn period(start: DateTime, today: DateTime) -> Period {
    let days_ago = start.days_until(today);
    let since_monday = today.weekday() as i64;
    match days_ago {
        ..=0 => Period::Today,
        1 => Period::Yesterday,
        _ if days_ago <= since_monday => Period::ThisWeek,
        _ if days_ago <= since_monday + 7 => Period::LastWeek,
        _ => Period::Earlier,
    }
}

/// Where a recording is listed: each recording in one place only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Pinned,
    /// Waiting for the user: to process (a trim pending included), failed, capture interrupted,
    /// or done with passages to check, those within the window only.
    ToReview,
    /// Its period; [`Period::Earlier`] is « Plus tôt », by month.
    Period(Period),
}

/// The recording waits for the user whatever its date: to process, failed, capture interrupted.
fn waiting(m: &Recording) -> bool {
    matches!(m.status, Status::ToProcess | Status::Failed { .. } | Status::CaptureInterrupted)
}

/// Where the recording is listed, seen from `today`. Recordings in the queue stay where their date
/// puts them; a summary not opened yet is no reason to review (it keeps its unread dot).
pub fn place(m: &Recording, today: DateTime) -> Place {
    let p = period(m.start, today);
    if m.pinned {
        Place::Pinned
    } else if waiting(m) || (m.status == Status::Done && m.pending_passages() > 0 && p != Period::Earlier) {
        Place::ToReview
    } else {
        Place::Period(p)
    }
}

/// What a row's status slot shows, from the least urgent: a collapsed section shows its most
/// urgent one in place of its count.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Urgency {
    Unread,
    Attention,
    Running,
}

fn urgency(m: &Recording, place: Place) -> Option<Urgency> {
    if m.status.in_queue() {
        Some(Urgency::Running)
    } else if waiting(m) || place == Place::ToReview {
        Some(Urgency::Attention)
    } else if m.is_new {
        Some(Urgency::Unread)
    } else {
        None
    }
}

/// How many recordings an expanded month lists, and adds with « Afficher plus ».
pub const MONTH_PAGE: usize = 20;
/// The months « Plus tôt » lists before « Mois précédents… ».
const RECENT_MONTHS: usize = 12;
const MONTHS: [&str; 12] = ["Janvier", "Février", "Mars", "Avril", "Mai", "Juin", "Juillet", "Août", "Septembre", "Octobre", "Novembre", "Décembre"];

/// Which sections and months are collapsed, by name: `pinned`, `to-review`, `today`,
/// `yesterday`, `this-week`, `last-week`, `earlier`, `older-months` (« Mois précédents… ») and
/// each month (`2026-11`). Only what the user toggled is kept, and remembered across launches
/// (`settings.json`); the rest keeps its default: « Plus tôt », « Mois précédents… » and the months
/// collapsed, the others expanded.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Folds(BTreeMap<String, bool>);

impl Folds {
    pub fn from_remembered(folds: BTreeMap<String, bool>) -> Folds {
        Folds(folds)
    }
    /// What to remember.
    pub fn remembered(&self) -> &BTreeMap<String, bool> {
        &self.0
    }
    pub fn collapsed(&self, name: &str) -> bool {
        self.0.get(name).copied().unwrap_or_else(|| matches!(name, "earlier" | "older-months") || name.starts_with(|c: char| c.is_ascii_digit()))
    }
    pub fn toggle(&mut self, name: &str) {
        let collapsed = !self.collapsed(name);
        self.0.insert(name.to_string(), collapsed);
    }
}

impl App {
    /// Collapses or expands a section or a month, and remembers it.
    pub fn toggle_fold(&mut self, name: &str) {
        self.folds.toggle(name);
        if self.live
            && self.folder.is_some()
            && let Err(e) = crate::settings::remember_sidebar_folds(self.folds.remembered())
        {
            eprintln!("greffier: settings: {e}");
        }
    }
    /// Pins or unpins a recording (« Épingler », « Retirer des épinglées »).
    pub fn pin(&mut self, id: RecordingId, pinned: bool) {
        self.menu = None;
        self.command(Command::Pin { recording: id, pinned });
    }
}

// The nav rows' lines (rune_kit's SidebarRow: 8 inset, a 16 icon slot, a 6 gap). The record
// button is boxed but lays out on them, so its icon, label and shortcut continue the rows below.
const ROW_INSET: f32 = 8.0;
const ICON_SLOT: f32 = 16.0;
const ICON_GAP: f32 = 6.0;

fn record_button(s: &App, k: &Kit) -> El {
    let r = red();
    let (label, icon) = match s.core.capture() {
        Some(rec) => (format!("Arrêter · {}", ui::ts(rec.duration)), &ui::STOP),
        None => ("Enregistrer une réunion".to_string(), &ui::RECORD),
    };
    let recorded = s.recorded();
    let pulse = if recorded { 0.55 + 0.45 * (s.rec_phase * 3.2).cos().abs() as f32 } else { 1.0 };
    row()
        .key("record")
        .w_full()
        .h(38.0)
        .px(ROW_INSET)
        .gap(ICON_GAP)
        .center_y()
        .radius(10.0)
        .fill(if recorded { r.alpha(0.16) } else { k.c.layer_02 })
        .border(1.0, if recorded { r.alpha(0.45) } else { k.c.border_muted })
        .hover(k.c.hover)
        .press(k.c.pressed)
        .cursor(rune::Cursor::Pointer)
        .role("button")
        .label(label.clone())
        .child(row().size(ICON_SLOT, ICON_SLOT).center().child(glyph(icon, 14.0, r).opacity(pulse)))
        .child(text(label).font(tnum(k.ty.ui_medium)).color(k.c.text_base).grow(1.0).min_w(0.0).truncate())
        .child(text(crate::pages::shortcut_caps(s).concat()).font(k.ty.small).color(k.c.text_faint))
        .on_press(|s: &mut App| {
            if s.recorded() {
                if s.page == Page::Capture { s.stop_capture() } else { s.page = Page::Capture }
            } else {
                s.start_capture()
            }
        })
}

// rune_kit draws a section's title and an unselected row's title in the same `text_muted`, so the
// periods and their recordings blend together (issue #41). It has no colour setters for them: each
// is built with a copy of the kit whose tokens moved along the kit's own ramp (`text_base`,
// `text_muted`, `text_faint`), so both appearances follow. A moved token recolours everything
// that build draws in it; replace these kits with rune_kit colour setters if it ever gets them.

/// The kit for the sections' headers, one step dimmer: the title in `text_faint`, like the count
/// (`text_faint` keeps 3:1 on the sidebar in both appearances; the count stays there).
fn section_kit(k: &Kit) -> Kit {
    let mut h = k.clone();
    h.c.text_muted = k.c.text_faint;
    h
}

/// The kit for the recordings' rows: an unselected title a third of the way from `text_muted` to
/// `text_base`, which stays the selected row's, so the selection still stands out where its fill
/// is faint (dark). The subtitle moves up to `text_muted` with `SidebarRow::subtitle_color`.
fn recording_kit(k: &Kit) -> Kit {
    let mut r = k.clone();
    r.c.text_muted = toward(k.c.text_muted, k.c.text_base, 1.0 / 3.0);
    r
}

/// The colour `t` of the way from `a` to `b`, in Oklab: as far as the eye sees it.
fn toward(a: Color, b: Color, t: f32) -> Color {
    let (a, b) = (a.to_oklab(), b.to_oklab());
    Color::from_oklab(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t))
}

/// What the recording waits for from the user, for its row's badge: « à traiter », « fin à
/// confirmer »…, « échec », « interrompue », « 2 à vérifier ».
fn waiting_for(s: &App, m: &Recording) -> Option<String> {
    use greffier_core::trim::TrimState;
    match &m.status {
        Status::ToProcess => Some(
            // A trim waiting for the user, after an import that did not open the recording, say.
            match s.core.trim(m.id) {
                None => "à traiter",
                Some(TrimState::Analyzing) => "recherche de la fin",
                Some(TrimState::Proposed { .. }) => "fin à confirmer",
                Some(TrimState::NotFound) => "fin à placer",
                Some(TrimState::Trimming { .. }) => "recadrage",
            }
            .into(),
        ),
        Status::Failed { .. } => Some("échec".into()),
        Status::CaptureInterrupted => Some("interrompue".into()),
        Status::Done if m.pending_passages() > 0 => Some(format!("{} à vérifier", m.pending_passages())),
        _ => None,
    }
}

/// A recording's row in `place`, `depth` steps in (a month's recordings); `rows` is [`recording_kit`],
/// `k` the app's kit (its right-click menu).
fn recording_row(s: &App, m: &Recording, place: Place, depth: u8, k: &Kit, rows: &Kit, layer: &mut Vec<El>) -> El {
    let id = m.id;
    // The window's sections say the day; elsewhere the row says it.
    let start = match place {
        Place::Period(p) if p != Period::Earlier => m.start.short_time(),
        _ => format!("{} {}", m.start.short_day(), m.start.short_time()),
    };
    let badge = waiting_for(s, m);
    // A badge takes the room of the duration, which the recording's page gives.
    let subtitle = match &m.status {
        Status::Pending(_) | Status::Running { .. } => format!("{start} · {}", ui::status_line(s, m)),
        _ if badge.is_some() => start,
        _ => format!("{start} · {}", ui::dur(m.duration)),
    };
    let title = crate::recording::display_title(m, false);
    let mut r = SidebarRow::new(title)
        .height(46.0)
        .depth(depth)
        .subtitle(subtitle)
        .subtitle_color(k.c.text_muted)
        .selected(s.page == Page::Recording(id) || s.menu.is_some_and(|(mid, _)| mid == id))
        .on_select(move |s: &mut App, tx| s.open_from_sidebar(id, tx));
    if let Some(b) = badge {
        r = r.badge(b);
    }
    r = match urgency(m, place) {
        Some(Urgency::Running) => r.status(RowStatus::Busy),
        Some(Urgency::Attention) => r.status(RowStatus::Attention),
        Some(Urgency::Unread) => r.status(RowStatus::Unread),
        None => r,
    };
    let el = r.build(rows).key(format!("m{id}")).on_secondary_press(move |s: &mut App, p, _| s.menu = Some((id, p)));
    let point = s.menu.filter(|(mid, _)| *mid == id).map(|(_, p)| p);
    if point.is_none() {
        return el;
    }
    // Labels share one line: an item without an icon keeps the icon's slot (14, as rune_kit draws it).
    let plain = |label: &str| MenuItem::new(label.to_owned()).lead(rune::el().size(14.0, 14.0));
    let mut menu = context_menu(format!("menu{id}"), el, point)
        .item(plain("Ouvrir").on_select(move |s: &mut App| {
            s.menu = None;
            s.open(id);
        }));
    if !m.utterances.is_empty() {
        menu = menu.item(plain("Lire la transcription").on_select(move |s: &mut App| {
            s.menu = None;
            s.open(id);
            s.tab = Tab::Transcript;
        }));
    }
    // A trim pending holds the processing: it is settled on the recording's page.
    let trim_pending = s.core.trim(id).is_some();
    if m.status == Status::ToProcess && !trim_pending {
        menu = menu.item(MenuItem::new("Transcrire et faire le bilan").icon(&ui::SPARK).on_select(move |s: &mut App| {
            s.menu = None;
            s.process(id);
        }));
    }
    if trim::can_trim(s, m) {
        menu = menu.item(MenuItem::new("Recadrer…").icon(&ui::SCISSORS).on_select(move |s: &mut App| {
            s.menu = None;
            s.open(id);
            s.find_trim_end(id);
        }));
    }
    if redo::can_redo(m, Stage::Summary) {
        menu = menu.item(MenuItem::new("Refaire le bilan").icon(&ui::SPARK).on_select(move |s: &mut App| s.redo(id, Stage::Summary)));
    }
    if redo::can_redo(m, Stage::Review) {
        menu = menu.item(plain("Refaire la relecture").on_select(move |s: &mut App| s.redo(id, Stage::Review)));
    }
    if redo::can_redo(m, Stage::Transcription) && !trim_pending {
        menu = menu.item(plain("Refaire la transcription…").on_select(move |s: &mut App| s.start_redo_transcription(id)));
    }
    menu = match m.pinned {
        false => menu.item(MenuItem::new("Épingler").icon(&ui::PIN).on_select(move |s: &mut App| s.pin(id, true))),
        true => menu.item(MenuItem::new("Retirer des épinglées").icon(&ui::PIN_OFF).on_select(move |s: &mut App| s.pin(id, false))),
    };
    let busy = matches!(m.status, Status::Running { .. });
    menu.item(plain("Changer le titre…").disabled(busy).on_select(move |s: &mut App| s.start_rename(id)))
        .separator()
        .item(MenuItem::new("Afficher dans le Finder").icon(&ui::FOLDER).on_select(move |s: &mut App| {
            s.menu = None;
            s.reveal(id);
        }))
        .item(plain("Copier le bilan en Markdown").disabled(m.summary.trim().is_empty()).on_select_tx(move |s: &mut App, tx| {
            s.menu = None;
            s.copy_summary(id, tx);
        }))
        .separator()
        .item(plain("Supprimer…").danger(true).shortcut("⌘⌫").on_select(move |s: &mut App| {
            s.menu = None;
            s.confirm_delete = Some(id);
        }))
        .min_width(250.0)
        .on_close(|s: &mut App| s.menu = None)
        .build(k, layer)
}

pub fn view(s: &App, k: &Kit, layer: &mut Vec<El>) -> El {
    let nav = |label: &str, icon: &'static rune::Icon, page: Page| {
        SidebarRow::new(label.to_owned()).icon(icon).height(32.0).selected(s.page == page).on_select(move |s: &mut App, _| s.page = page)
    };
    let mut sb = Sidebar::new()
        .label("Enregistrements")
        .inset(0.0)
        .header_gap(4.0)
        .header_padding(0.0, 14.0)
        .row_gap(2.0)
        .header(col().w_full().pb(8.0).child(record_button(s, k)))
        .header(nav("Vue d'ensemble", &ui::HOME, Page::Overview).build(k).key("nav-home"))
        .header(
            SidebarRow::new("Rechercher")
                .icon(&ui::SEARCH)
                .detail("⌘K")
                .height(32.0)
                .selected(s.search.is_some())
                .on_select(|s: &mut App, _| s.open_search())
                .build(k)
                .key("nav-search"),
        )
        .footer(nav("Réglages", &ui::SLIDERS, Page::Settings).build(k).key("nav-settings"));
    let lists = Lists::of(s);
    let cx = Cx { s, k, headers: section_kit(k), rows: recording_kit(k), open: lists.open };
    let (pinned, to_review) = (lists.pinned, lists.to_review);
    if !pinned.is_empty() {
        sb = sb.child(cx.section("pinned", "Épinglées", Place::Pinned, &pinned, layer));
    }
    if !to_review.is_empty() {
        sb = sb.child(cx.section("to-review", "À revoir", Place::ToReview, &to_review, layer));
    }
    let names = [("today", "Aujourd'hui"), ("yesterday", "Hier"), ("this-week", "Cette semaine"), ("last-week", "Semaine dernière")];
    for ((name, title), (p, recordings)) in names.into_iter().zip(lists.window) {
        if !recordings.is_empty() {
            sb = sb.child(cx.section(name, title, Place::Period(p), &recordings, layer));
        }
    }
    if !lists.earlier.is_empty() {
        sb = sb.child(cx.earlier(&lists.earlier, layer));
    }
    sb.build(k)
}

/// The recordings of each section, most recent first (as the core keeps them).
struct Lists<'a> {
    pinned: Vec<&'a Recording>,
    to_review: Vec<&'a Recording>,
    window: [(Period, Vec<&'a Recording>); 4],
    /// « Plus tôt », by month, newest first.
    earlier: Vec<((i32, u8), Vec<&'a Recording>)>,
    /// The recording open in the main pane.
    open: Option<RecordingId>,
}

impl<'a> Lists<'a> {
    fn of(s: &'a App) -> Lists<'a> {
        let today = s.core.today();
        let mut l = Lists {
            pinned: vec![],
            to_review: vec![],
            window: [Period::Today, Period::Yesterday, Period::ThisWeek, Period::LastWeek].map(|p| (p, vec![])),
            earlier: vec![],
            open: match s.page {
                Page::Recording(id) => Some(id),
                _ => None,
            },
        };
        for m in s.core.recordings() {
            match place(m, today) {
                Place::Pinned => l.pinned.push(m),
                Place::ToReview => l.to_review.push(m),
                Place::Period(Period::Earlier) => {
                    let month = (m.start.year, m.start.month);
                    match l.earlier.iter_mut().find(|(k, _)| *k == month) {
                        Some((_, v)) => v.push(m),
                        None => l.earlier.push((month, vec![m])),
                    }
                }
                Place::Period(p) => {
                    if let Some((_, v)) = l.window.iter_mut().find(|(q, _)| *q == p) {
                        v.push(m);
                    }
                }
            }
        }
        l.earlier.sort_by_key(|e| std::cmp::Reverse(e.0));
        l
    }
}

/// What builds the sections: the app, its kits, the open recording.
struct Cx<'a> {
    s: &'a App,
    k: &'a Kit,
    /// [`section_kit`], [`recording_kit`].
    headers: Kit,
    rows: Kit,
    open: Option<RecordingId>,
}

impl Cx<'_> {
    /// A section's or a month's header: its title, the disclosure, and its count, or once
    /// collapsed its most urgent status in its place. Keyed `<group>-header`.
    fn header(&self, group: &str, fold: &str, title: &str, urgent: Option<Urgency>, count: usize, depth: u8) -> El {
        let collapsed = self.s.folds.collapsed(fold);
        let name = fold.to_string();
        let mut h = SidebarHeader::new(title).collapsed(collapsed).on_toggle(move |s: &mut App, _| s.toggle_fold(&name));
        h = match urgent.filter(|_| collapsed) {
            Some(u) => h.action(self.status(u)),
            None => h.count(count),
        };
        let h = h.build(&self.headers).key(format!("{group}-header"));
        if depth == 0 { h } else { col().w_full().pl(INDENT * f32::from(depth)).child(h) }
    }

    /// A collapsed group's status, where its rows show theirs (rune_kit's `RowStatus` marks).
    fn status(&self, u: Urgency) -> El {
        let c = &self.k.c;
        let dot = |color| el().size(7.0, 7.0).radius(3.5).fill(color);
        let (key, mark, said) = match u {
            Urgency::Running => ("status-busy", Spinner::new().size(12.0).color(c.icon_muted).build(self.k), "Working"),
            Urgency::Attention => ("status-attention", dot(c.warning.icon), "Needs attention"),
            Urgency::Unread => ("status-unread", dot(c.bg_accent), "Unread"),
        };
        row().key(key).size(20.0, 20.0).center().label(said).child(mark)
    }

    fn row(&self, m: &Recording, place: Place, depth: u8, layer: &mut Vec<El>) -> El {
        recording_row(self.s, m, place, depth, self.k, &self.rows, layer)
    }

    /// The rows a group lists: all of them expanded (the first `limit`, and the open recording
    /// beyond), only the open recording collapsed.
    fn rows_of(&self, recordings: &[&Recording], place: Place, collapsed: bool, limit: usize, depth: u8, layer: &mut Vec<El>) -> Vec<El> {
        recordings
            .iter()
            .enumerate()
            .filter(|(i, m)| if collapsed { Some(m.id) == self.open } else { *i < limit || Some(m.id) == self.open })
            .map(|(_, m)| self.row(m, place, depth, layer))
            .collect()
    }

    fn group(&self, group: String, title: &str, header: El, rows: Vec<El>) -> El {
        col().key(group).role("group").label(title.to_owned()).w_full().gap(2.0).motion(self.k.motion.disclosure).child(header).children(rows)
    }

    fn most_urgent<'m>(recordings: impl IntoIterator<Item = &'m Recording>, place: Place) -> Option<Urgency> {
        recordings.into_iter().filter_map(|m| urgency(m, place)).max()
    }

    /// A top section: « Épinglées », « À revoir », a period of the window.
    fn section(&self, name: &str, title: &str, place: Place, recordings: &[&Recording], layer: &mut Vec<El>) -> El {
        let group = format!("sec-{name}");
        let urgent = Self::most_urgent(recordings.iter().copied(), place);
        let header = self.header(&group, name, title, urgent, recordings.len(), 0);
        let rows = self.rows_of(recordings, place, self.s.folds.collapsed(name), usize::MAX, 0, layer);
        self.group(group, title, header, rows)
    }

    /// « Plus tôt »: the 12 most recent months, then « Mois précédents… » for the others.
    fn earlier(&self, months: &[((i32, u8), Vec<&Recording>)], layer: &mut Vec<El>) -> El {
        let place = Place::Period(Period::Earlier);
        let all = || months.iter().flat_map(|(_, v)| v.iter().copied());
        let title = "Plus tôt";
        let header = self.header("sec-earlier", "earlier", title, Self::most_urgent(all(), place), all().count(), 0);
        let rows = if self.s.folds.collapsed("earlier") {
            all().filter(|m| Some(m.id) == self.open).map(|m| self.row(m, place, 0, layer)).collect()
        } else {
            let (recent, older) = months.split_at(months.len().min(RECENT_MONTHS));
            let mut rows: Vec<El> = recent.iter().map(|(month, v)| self.month(*month, v, layer)).collect();
            if !older.is_empty() {
                rows.push(self.older_months(older, layer));
            }
            rows
        };
        self.group("sec-earlier".into(), title, header, rows)
    }

    /// « Mois précédents… »: the months before the 12 most recent, collapsed by default.
    fn older_months(&self, months: &[((i32, u8), Vec<&Recording>)], layer: &mut Vec<El>) -> El {
        let place = Place::Period(Period::Earlier);
        let all = || months.iter().flat_map(|(_, v)| v.iter().copied());
        let title = "Mois précédents…";
        let header = self.header("sec-older-months", "older-months", title, Self::most_urgent(all(), place), all().count(), 1);
        let rows = if self.s.folds.collapsed("older-months") {
            all().filter(|m| Some(m.id) == self.open).map(|m| self.row(m, place, 1, layer)).collect()
        } else {
            months.iter().map(|(month, v)| self.month(*month, v, layer)).collect()
        };
        self.group("sec-older-months".into(), title, header, rows)
    }

    /// A month of « Plus tôt » (« Novembre 2026 »): 20 recordings, then « Afficher plus ».
    fn month(&self, (year, month): (i32, u8), recordings: &[&Recording], layer: &mut Vec<El>) -> El {
        let place = Place::Period(Period::Earlier);
        let name = format!("{year:04}-{month:02}");
        let group = format!("month-{name}");
        let title = format!("{} {year}", MONTHS.get(usize::from(month).wrapping_sub(1)).copied().unwrap_or("?"));
        let collapsed = self.s.folds.collapsed(&name);
        let header = self.header(&group, &name, &title, Self::most_urgent(recordings.iter().copied(), place), recordings.len(), 1);
        let limit = self.s.shown.get(&(year, month)).copied().unwrap_or(MONTH_PAGE);
        let mut rows = self.rows_of(recordings, place, collapsed, limit, 1, layer);
        if !collapsed && recordings.len() > limit {
            rows.push(
                SidebarRow::new("Afficher plus")
                    .height(28.0)
                    .depth(1)
                    .on_select(move |s: &mut App, _| *s.shown.entry((year, month)).or_insert(MONTH_PAGE) += MONTH_PAGE)
                    .build(&self.headers)
                    .key(format!("more-{name}")),
            );
        }
        self.group(group, &title, header, rows)
    }
}
