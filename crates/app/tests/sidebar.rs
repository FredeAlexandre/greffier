//! The bounded sidebar (issue #84): whatever the number of recordings, the first screen lists the
//! pinned recordings, those to review, the two weeks of the window and a collapsed « Plus tôt »;
//! older recordings wait there by month, 20 at a time. A collapsed section shows its most urgent
//! status, and the open recording stays visible under it. The pin round-trips through the sheet.

mod support;

use std::collections::BTreeSet;

use greffier::{App, Page, Period, period};
use greffier_core::{DateTime, Greffier, Recording, RecordingId, PassageStatus, PassageToCheck, Role, Status, demo};
use rune::Runtime;
use support::*;

/// The day after `d` (months of the calendar, leap years included).
fn next_day(d: DateTime) -> DateTime {
    let leap = d.year % 4 == 0 && (d.year % 100 != 0 || d.year % 400 == 0);
    let last = match d.month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    match (d.day == last, d.month == 12) {
        (false, _) => DateTime { day: d.day + 1, ..d },
        (true, false) => DateTime { month: d.month + 1, day: 1, ..d },
        (true, true) => DateTime { year: d.year + 1, month: 1, day: 1, ..d },
    }
}

fn done(id: RecordingId, start: DateTime, title: &str) -> Recording {
    let mut m = Recording::new(id, format!("{} - {title}", start.timestamp()), start, 1800.0);
    m.title = title.to_string();
    m.status = Status::Done;
    m
}

fn passage() -> PassageToCheck {
    PassageToCheck { utterance: 0, excerpt: "la recette".into(), hypothesis: None, relisten: String::new(), status: PassageStatus::Pending }
}

/// A recordings folder of two years: a daily on every weekday, a review on Mondays and, in
/// September 2026, an afternoon recording every weekday (a month of more than 40 recordings).
/// Among them: two pinned (one old, one in the window), an old recording to process, an old failed
/// one, an old one with passages to check (it stays in « Plus tôt »), a recent one with
/// passages (to review), a summary not opened yet in the window (it stays in its period).
struct Library {
    core: Greffier,
    pinned: Vec<RecordingId>,
    to_review: Vec<RecordingId>,
    old_passages: RecordingId,
    unread: RecordingId,
}

fn library() -> Library {
    let today = demo::TODAY;
    let mut d = DateTime::new(2024, 11, 22, 0, 0);
    let mut v = Vec::new();
    let mut id = 1;
    let mut add = |v: &mut Vec<Recording>, start: DateTime, title: &str| {
        v.push(done(id, start, title));
        id += 1;
        id - 1
    };
    while d.days_until(today) > 0 {
        if d.weekday() < 5 {
            add(&mut v, DateTime { hour: 9, minute: 30, ..d }, "Daily");
            if d.weekday() == 0 {
                add(&mut v, DateTime { hour: 14, minute: 0, ..d }, "Revue");
            }
            if (d.year, d.month) == (2026, 9) {
                add(&mut v, DateTime { hour: 16, minute: 0, ..d }, "Atelier");
            }
        }
        d = next_day(d);
    }
    add(&mut v, DateTime { hour: 9, minute: 0, ..today }, "Point du samedi");
    v.sort_by_key(|a| std::cmp::Reverse(a.start));
    fn find(v: &mut [Recording], y: i32, mo: u8, day: u8) -> &mut Recording {
        v.iter_mut().find(|m| (m.start.year, m.start.month, m.start.day) == (y, mo, day)).expect("a recording that day")
    }
    let old_pinned = find(&mut v, 2025, 6, 2);
    old_pinned.pinned = true;
    let old_pinned = old_pinned.id;
    let recent_pinned = find(&mut v, 2026, 11, 18);
    recent_pinned.pinned = true;
    let recent_pinned = recent_pinned.id;
    let to_process = find(&mut v, 2025, 3, 3);
    to_process.status = Status::ToProcess;
    let to_process = to_process.id;
    let failed = find(&mut v, 2026, 2, 3);
    failed.status = Status::Failed { stage: greffier_core::Stage::Review, message: "La CLI claude a échoué.".into() };
    let failed = failed.id;
    let old_passages = find(&mut v, 2026, 6, 29);
    old_passages.passages = vec![passage()];
    let old_passages = old_passages.id;
    let recent_passages = find(&mut v, 2026, 11, 17);
    recent_passages.passages = vec![passage(), passage()];
    let recent_passages = recent_passages.id;
    let unread = find(&mut v, 2026, 11, 19);
    unread.is_new = true;
    let unread = unread.id;
    assert!(v.len() > 500, "several hundred recordings: {}", v.len());
    Library { core: core_with(v), pinned: vec![recent_pinned, old_pinned], to_review: vec![recent_passages, failed, to_process], old_passages, unread }
}

/// The recordings listed as rows in the sidebar, by id.
fn rows(rt: &Runtime<App>) -> BTreeSet<RecordingId> {
    rt.elements()
        .into_iter()
        .filter(|e| !e.exiting && e.path.contains("/sidebar-list/"))
        .filter_map(|e| e.key.as_deref()?.strip_prefix('m')?.parse().ok())
        .collect()
}

/// The recordings listed under the element keyed `group`.
fn rows_in(rt: &Runtime<App>, group: &str) -> Vec<RecordingId> {
    let within = format!("/{group}/");
    let mut ids: Vec<RecordingId> = rt
        .elements()
        .into_iter()
        .filter(|e| !e.exiting && e.path.contains(&within))
        .filter_map(|e| e.key.as_deref()?.strip_prefix('m')?.parse().ok())
        .collect();
    ids.dedup();
    ids
}

/// The keys of the elements shown whose key starts with `prefix`, in order.
fn keys_starting(rt: &Runtime<App>, prefix: &str) -> Vec<String> {
    let mut keys: Vec<String> = rt.elements().into_iter().filter(|e| !e.exiting).filter_map(|e| e.key.filter(|k| k.starts_with(prefix))).collect();
    keys.dedup();
    keys
}

/// Scrolls the sidebar with the wheel until the element keyed `key` is inside its visible part.
fn scroll_sidebar_to(rt: &mut Runtime<App>, key: &str) {
    rt.set_wheel_glide(false);
    let [x, top, _, h] = rect(rt, "sidebar-scroll");
    let inside = top + 16.0..top + h - 16.0;
    for _ in 0..400 {
        let (_, y) = rt.find(key).unwrap_or_else(|| panic!("no element keyed {key:?}"));
        if inside.contains(&y) {
            return;
        }
        rt.wheel(x + 20.0, top + h / 2.0, if y < inside.start { 120.0 } else { -120.0 });
        rt.frame(1.0 / 30.0);
    }
    panic!("could not scroll {key} into the sidebar");
}

/// A click on a section's or a month's header.
fn toggle(rt: &mut Runtime<App>, group: &str) {
    let header = format!("{group}-header");
    scroll_sidebar_to(rt, &header);
    tap(rt, &header);
    wait_for_motion(rt);
}

fn the_window(core: &Greffier) -> BTreeSet<RecordingId> {
    let today = core.today();
    core.recordings().iter().filter(|m| period(m.start, today) != Period::Earlier).map(|m| m.id).collect()
}

// --- Sections ---------------------------------------------------------------------------------

#[test]
fn the_first_screen_holds_the_pinned_the_to_review_the_window_and_a_collapsed_earlier() {
    let l = library();
    let window = the_window(&l.core);
    let rt = app_on(l.core);

    let mut expected: BTreeSet<RecordingId> = window;
    expected.extend(&l.pinned);
    expected.extend(&l.to_review);
    assert_eq!(rows(&rt), expected, "nothing else is listed: not the hundreds of older recordings");
    assert!(expected.len() < 30, "the first screen stays short: {} rows", expected.len());

    assert_eq!(rows_in(&rt, "sec-pinned"), l.pinned, "pinned first, most recent first");
    assert_eq!(rows_in(&rt, "sec-to-review"), l.to_review, "to review, most recent first");
    assert!(shown(&rt, "sec-earlier-header"), "« Plus tôt » is there");
    assert!(keys_starting(&rt, "month-").is_empty(), "« Plus tôt » is collapsed: no month shows");
    let order: Vec<String> = keys_starting(&rt, "sec-").into_iter().filter(|k| !k.ends_with("-header")).collect();
    assert_eq!(order, ["sec-pinned", "sec-to-review", "sec-today", "sec-yesterday", "sec-this-week", "sec-last-week", "sec-earlier"]);
}

#[test]
fn each_recording_is_listed_in_one_section_only() {
    let l = library();
    let mut rt = app_on(l.core);
    let ids: Vec<RecordingId> = rt.elements().into_iter().filter(|e| !e.exiting && e.path.contains("/sidebar-list/")).filter_map(|e| e.key.as_deref()?.strip_prefix('m')?.parse().ok()).collect();
    let unique: BTreeSet<RecordingId> = ids.iter().copied().collect();
    assert_eq!(ids.len(), unique.len(), "a recording appears once");
    // A recording waiting for the user, once pinned, is listed with the pinned ones only.
    let waiting = l.to_review[2];
    rt.update(|s, _| s.pin(waiting, true));
    settle(&mut rt);
    assert!(rows_in(&rt, "sec-pinned").contains(&waiting));
    assert!(!rows_in(&rt, "sec-to-review").contains(&waiting));
}

#[test]
fn a_summary_not_opened_yet_keeps_its_period_and_its_unread_dot() {
    let l = library();
    let rt = app_on(l.core);
    assert!(!rows_in(&rt, "sec-to-review").contains(&l.unread));
    assert!(rows_in(&rt, "sec-this-week").contains(&l.unread));
    let row = format!("/m{}/", l.unread);
    assert!(rt.elements().iter().any(|e| !e.exiting && e.key.as_deref() == Some("status-mark") && e.path.contains(&row)), "its dot");
}

#[test]
fn passages_to_check_bring_a_recording_to_review_only_within_the_window() {
    let l = library();
    let mut rt = app_on(l.core);
    assert!(!rows(&rt).contains(&l.old_passages), "an old recording with passages stays in « Plus tôt »");
    toggle(&mut rt, "sec-earlier");
    toggle(&mut rt, "month-2026-06");
    assert!(rows_in(&rt, "month-2026-06").contains(&l.old_passages), "among the month's 20 most recent");
    let row = format!("/m{}/", l.old_passages);
    assert!(rt.elements().iter().any(|e| !e.exiting && e.key.as_deref() == Some("badge") && e.path.contains(&row)), "with its badge");
}

#[test]
fn earlier_lists_the_twelve_latest_months_then_the_previous_months() {
    let l = library();
    let mut rt = app_on(l.core);
    toggle(&mut rt, "sec-earlier");
    let months: Vec<String> = keys_starting(&rt, "month-").into_iter().filter(|k| !k.ends_with("-header")).collect();
    assert_eq!(months.len(), 12, "{months:?}");
    assert_eq!(months[0], "month-2026-11", "newest first");
    assert_eq!(months[11], "month-2025-12");
    assert!(shown(&rt, "sec-older-months-header"), "« Mois précédents… » for the rest");
    assert!(rows_in(&rt, "sec-earlier").is_empty(), "each month is collapsed by default");

    toggle(&mut rt, "sec-older-months");
    let all: Vec<String> = keys_starting(&rt, "month-").into_iter().filter(|k| !k.ends_with("-header")).collect();
    assert!(all.len() > 12 && all.last().is_some_and(|m| m == "month-2024-11"), "{all:?}");
    assert!(rows_in(&rt, "sec-earlier").is_empty(), "the previous months are collapsed too");
}

#[test]
fn an_expanded_month_lists_twenty_recordings_then_twenty_more_on_demand() {
    let l = library();
    let in_september: Vec<RecordingId> = l.core.recordings().iter().filter(|m| (m.start.year, m.start.month) == (2026, 9) && !m.pinned).map(|m| m.id).collect();
    assert!(in_september.len() > 40);
    let mut rt = app_on(l.core);
    toggle(&mut rt, "sec-earlier");
    toggle(&mut rt, "month-2026-09");
    assert_eq!(rows_in(&rt, "month-2026-09"), in_september[..20], "the 20 most recent");

    scroll_sidebar_to(&mut rt, "more-2026-09");
    tap(&mut rt, "more-2026-09");
    assert_eq!(rows_in(&rt, "month-2026-09"), in_september[..40]);
    scroll_sidebar_to(&mut rt, "more-2026-09");
    tap(&mut rt, "more-2026-09");
    assert_eq!(rows_in(&rt, "month-2026-09"), in_september);
    assert!(!shown(&rt, "more-2026-09"), "nothing more to show");
}

// --- Collapsing -------------------------------------------------------------------------------

/// The status the header of `group` shows: `busy`, `attention`, `unread`, or `count`.
fn header_shows(rt: &Runtime<App>, group: &str) -> &'static str {
    let within = format!("/{group}-header/");
    let keys: Vec<String> = rt.elements().into_iter().filter(|e| !e.exiting && e.path.contains(&within)).filter_map(|e| e.key).collect();
    for (key, what) in [("status-busy", "busy"), ("status-attention", "attention"), ("status-unread", "unread"), ("count", "count")] {
        if keys.iter().any(|k| k == key) {
            return what;
        }
    }
    panic!("{group}'s header shows nothing: {keys:?}")
}

#[test]
fn a_collapsed_section_shows_its_most_urgent_status_in_place_of_its_count() {
    let l = library();
    let mut rt = app_on(l.core);
    assert_eq!(header_shows(&rt, "sec-to-review"), "count", "expanded: the count");
    toggle(&mut rt, "sec-to-review");
    assert_eq!(header_shows(&rt, "sec-to-review"), "attention");
    assert!(rows_in(&rt, "sec-to-review").is_empty());

    toggle(&mut rt, "sec-this-week");
    assert_eq!(header_shows(&rt, "sec-this-week"), "unread", "a summary not opened yet");
}

#[test]
fn a_recording_being_processed_is_more_urgent_than_an_unread_one() {
    let today = demo::TODAY;
    let monday = DateTime::new(today.year, today.month, today.day - today.weekday() as u8, 9, 30);
    let mut unread = done(1, DateTime { hour: 11, ..monday }, "Bilan pas encore lu");
    unread.is_new = true;
    let mut queued = done(2, monday, "En file");
    queued.status = Status::Pending(greffier_core::Stage::Summary);
    let mut rt = app_on(core_with(vec![unread, queued]));
    tap(&mut rt, "sec-this-week-header");
    settle(&mut rt);
    assert_eq!(header_shows(&rt, "sec-this-week"), "busy");
}

#[test]
fn a_section_with_nothing_urgent_keeps_its_count_once_collapsed() {
    let l = library();
    let mut rt = app_on(l.core);
    toggle(&mut rt, "sec-yesterday");
    assert_eq!(header_shows(&rt, "sec-yesterday"), "count", "nothing urgent: the count stays");
}

#[test]
fn the_open_recording_stays_visible_under_its_collapsed_section_or_month() {
    let l = library();
    let mut rt = app_on(l.core);
    let this_week = state(&mut rt, |s| s.core.recordings().iter().find(|m| period(m.start, s.core.today()) == Period::ThisWeek && !m.pinned && m.pending_passages() == 0).map(|m| m.id).unwrap());
    let others = rows_in(&rt, "sec-this-week").len();
    assert!(others > 1);
    tap(&mut rt, &format!("m{this_week}"));
    toggle(&mut rt, "sec-this-week");
    assert_eq!(rows_in(&rt, "sec-this-week"), [this_week], "only the open recording");

    // An old recording, opened from its month: it stays under the month, then under « Plus tôt ».
    toggle(&mut rt, "sec-earlier");
    toggle(&mut rt, "month-2026-03");
    let old = rows_in(&rt, "month-2026-03")[3];
    scroll_sidebar_to(&mut rt, &format!("m{old}"));
    tap(&mut rt, &format!("m{old}"));
    assert!(state(&mut rt, |s| s.page == Page::Recording(old)));
    toggle(&mut rt, "month-2026-03");
    assert_eq!(rows_in(&rt, "month-2026-03"), [old]);
    toggle(&mut rt, "sec-earlier");
    assert_eq!(rows_in(&rt, "sec-earlier"), [old]);
    assert!(keys_starting(&rt, "month-").is_empty());
}

#[test]
fn which_sections_and_months_are_collapsed_is_remembered_across_launches() {
    let l = library();
    let core = l.core;
    let mut rt = app_on(core);
    toggle(&mut rt, "sec-earlier");
    toggle(&mut rt, "month-2026-09");
    toggle(&mut rt, "sec-today");
    let remembered = state(&mut rt, |s| s.folds.remembered().clone());

    let app = temp_folder();
    greffier_core::settings::PersistedSettings { sidebar_folds: remembered, ..Default::default() }.remember(&app).unwrap();
    let read = greffier_core::settings::PersistedSettings::read(&app).sidebar_folds;

    let mut next = app_on(library().core);
    next.update(|s, _| s.folds = greffier::Folds::from_remembered(read));
    settle(&mut next);
    assert!(keys_starting(&next, "month-").contains(&"month-2026-09".to_string()), "« Plus tôt » expanded");
    assert_eq!(rows_in(&next, "month-2026-09").len(), 20, "September expanded");
    assert_eq!(header_shows(&next, "sec-today"), "count");
    assert!(rows_in(&next, "sec-today").is_empty(), "today collapsed");
}

// --- Pin --------------------------------------------------------------------------------------

/// The core tests' sample recordings, on disk.
fn library_on_disk() -> Runtime<App> {
    app_on(Greffier::open(fixtures_folder(), demo::adapters()))
}

fn sheet_of(rt: &mut Runtime<App>, id: RecordingId) -> std::path::PathBuf {
    state(rt, |s| {
        let name = s.core.recording(id).unwrap().folder_name.clone();
        s.core.folder().file(&name, Role::Sheet)
    })
}

#[test]
fn pin_and_unpin_from_the_right_click_menu_round_trip_through_the_sheet() {
    let mut rt = library_on_disk();
    let id = state(&mut rt, |s| s.core.recordings().iter().find(|m| m.status == Status::Done).unwrap().id);
    let sheet = sheet_of(&mut rt, id);
    assert!(!shown(&rt, "sec-pinned"), "no pinned recording: no section");

    secondary_tap(&mut rt, &format!("m{id}"));
    choose(&mut rt, &format!("menu{id}"), "Épingler");
    assert_eq!(rows_in(&rt, "sec-pinned"), [id]);
    assert!(std::fs::read_to_string(&sheet).unwrap().contains("\nepinglee: true\n"));

    secondary_tap(&mut rt, &format!("m{id}"));
    choose(&mut rt, &format!("menu{id}"), "Retirer des épinglées");
    assert!(!shown(&rt, "sec-pinned"));
    assert!(!std::fs::read_to_string(&sheet).unwrap().contains("epinglee"));
}

#[test]
fn a_pin_made_outside_the_app_is_taken_into_account() {
    let mut rt = library_on_disk();
    let id = state(&mut rt, |s| s.core.recordings()[0].id);
    let sheet = sheet_of(&mut rt, id);
    let md = std::fs::read_to_string(&sheet).unwrap();
    std::fs::write(&sheet, md.replacen("statut:", "epinglee: true\nstatut:", 1)).unwrap();

    // What the folder's watch makes `poll` do.
    rt.update(|s, _| _ = s.core.rescan_folder());
    settle(&mut rt);
    assert_eq!(rows_in(&rt, "sec-pinned"), [id]);

    std::fs::write(&sheet, md).unwrap();
    rt.update(|s, _| _ = s.core.rescan_folder());
    settle(&mut rt);
    assert!(!shown(&rt, "sec-pinned"));
}
