//! Sidebar: record button, navigation, meetings by period, right-click menu.

use rune::{Color, El, col, row, text};
use rune_kit::shell::{RowStatus, Sidebar, SidebarRow, SidebarSection};
use rune_kit::{Kit, MenuItem, context_menu};

use greffier_core::{DateTime, Stage, Meeting, Status};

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

/// The section of a meeting that started on `start`, seen from `today`. Weeks start on Monday;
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

// The nav rows' lines (rune_kit's SidebarRow: 8 inset, a 16 icon slot, a 6 gap). The record
// button is boxed but lays out on them, so its icon, label and shortcut continue the rows below.
const ROW_INSET: f32 = 8.0;
const ICON_SLOT: f32 = 16.0;
const ICON_GAP: f32 = 6.0;

fn record_button(s: &App, k: &Kit) -> El {
    let r = red();
    let (label, icon) = match s.core.recording() {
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
                if s.page == Page::Recording { s.stop_recording() } else { s.page = Page::Recording }
            } else {
                s.start_recording()
            }
        })
}

// rune_kit draws a section's title and an unselected row's title in the same `text_muted`, so the
// periods and their meetings blend together (issue #41). It has no colour setters for them: each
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

/// The kit for the meetings' rows: an unselected title a third of the way from `text_muted` to
/// `text_base`, which stays the selected row's, so the selection still stands out where its fill
/// is faint (dark). The subtitle moves up to `text_muted` with `SidebarRow::subtitle_color`.
fn meeting_kit(k: &Kit) -> Kit {
    let mut r = k.clone();
    r.c.text_muted = toward(k.c.text_muted, k.c.text_base, 1.0 / 3.0);
    r
}

/// The colour `t` of the way from `a` to `b`, in Oklab: as far as the eye sees it.
fn toward(a: Color, b: Color, t: f32) -> Color {
    let (a, b) = (a.to_oklab(), b.to_oklab());
    Color::from_oklab(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t))
}

/// A meeting's row; `rows` is [`meeting_kit`], `k` the app's kit (its right-click menu).
fn meeting_row(s: &App, m: &Meeting, k: &Kit, rows: &Kit, layer: &mut Vec<El>) -> El {
    let id = m.id;
    let start = m.start.short_time();
    let subtitle = match &m.status {
        Status::Done if m.pending_passages() > 0 => format!("{start} · {} · {} à vérifier", ui::dur(m.duration), m.pending_passages()),
        Status::Done => format!("{start} · {}", ui::dur(m.duration)),
        Status::ToProcess => {
            // A trim waiting for the user, after an import that did not open the meeting, say.
            let waiting = match s.core.trim(m.id) {
                None => "à traiter",
                Some(greffier_core::trim::TrimState::Analyzing) => "recherche de la fin",
                Some(greffier_core::trim::TrimState::Proposed { .. }) => "fin à confirmer",
                Some(greffier_core::trim::TrimState::NotFound) => "fin à placer",
                Some(greffier_core::trim::TrimState::Trimming { .. }) => "recadrage",
            };
            format!("{start} · {} · {waiting}", ui::dur(m.duration))
        }
        _ => format!("{start} · {}", ui::status_line(s, m)),
    };
    let title = crate::meeting::display_title(m, false);
    let mut r = SidebarRow::new(title)
        .height(46.0)
        .subtitle(subtitle)
        .subtitle_color(k.c.text_muted)
        .selected(s.page == Page::Meeting(id) || s.menu.is_some_and(|(mid, _)| mid == id))
        .on_select(move |s: &mut App, tx| s.open_from_sidebar(id, tx));
    if m.status.in_queue() {
        r = r.status(RowStatus::Busy);
    } else if matches!(m.status, Status::ToProcess | Status::Failed { .. } | Status::RecordingInterrupted) {
        r = r.status(RowStatus::Attention);
    } else if m.is_new {
        r = r.status(RowStatus::Unread);
    }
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
    // A trim pending holds the processing: it is settled on the meeting's page.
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
        .label("Réunions")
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
    let today = s.core.today();
    let (headers, rows_kit) = (section_kit(k), meeting_kit(k));
    let names = ["Aujourd'hui", "Hier", "Cette semaine", "Semaine dernière", "Plus tôt"];
    for (gi, (name, p)) in names.iter().zip(Period::ALL).enumerate() {
        let rows: Vec<El> = s.core.meetings().iter().filter(|m| period(m.start, today) == p).map(|m| meeting_row(s, m, k, &rows_kit, layer)).collect();
        if rows.is_empty() {
            continue;
        }
        // Built here rather than by `Sidebar::section`, which would build it with the sidebar's kit.
        sb = sb.child(
            SidebarSection::new(*name)
                .key(format!("sec{gi}"))
                .count(rows.len())
                .collapsed(s.collapsed[gi])
                .on_toggle(move |s: &mut App, _| s.collapsed[gi] ^= true)
                .rows(rows)
                .build(&headers),
        );
    }
    sb.build(k)
}
