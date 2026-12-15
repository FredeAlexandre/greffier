//! A recording's kind (sheet: `nature: reunion | session`, ADR 0008): a meeting unless the sheet
//! says otherwise, kept by every write of the sheet, read again when the sheet is edited outside
//! the app, and never lost when what the user wrote there is not understood.

mod bench;

use bench::Bench;
use greffier_core::folder::{Import, read_folder_name};
use greffier_core::search::SearchQuery;
use greffier_core::{Command, DateTime, Event, Kind, RecordingId, Role, Status};

const RELEASE: &str = "2026-11-20 10h00 - Revue de release";

/// Writes `line` (`nature: session`) into a recording's sheet, outside the app.
fn write_in_sheet(bench: &Bench, folder_name: &str, line: &str) {
    let path = bench.greffier.folder().on_disk(folder_name, Role::Sheet);
    let sheet = bench.read(&path);
    let without: String = sheet.lines().filter(|l| !l.starts_with("nature:")).map(|l| format!("{l}\n")).collect();
    std::fs::write(&path, without.replacen("statut:", &format!("{line}\nstatut:"), 1)).unwrap();
}

/// The `nature` line of a recording's sheet, as it is on disk.
fn nature(bench: &Bench, id: RecordingId) -> Option<String> {
    let path = bench.greffier.folder().on_disk(&bench.recording(id).folder_name, Role::Sheet);
    bench.read(&path).lines().find(|l| l.starts_with("nature:")).map(str::to_string)
}

/// A 10-minute media outside the recordings folder.
fn media(bench: &Bench, name: &str) -> std::path::PathBuf {
    let folder = bench.folder.join("outside");
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join(name);
    greffier_core::fake::write_media(&file, 600.0).unwrap();
    file
}

fn import(bench: &mut Bench, import: Import) -> RecordingId {
    let events = bench.execute(Command::Import(import));
    events.iter().find_map(|e| if let Event::RecordingImported(id) = e { Some(*id) } else { None }).expect("the imported recording")
}

// --- Reading ---

#[test]
fn every_recording_without_a_nature_is_a_meeting() {
    let bench = Bench::on_fixtures();
    assert!(!bench.read(&bench.greffier.folder().file(RELEASE, Role::Sheet)).contains("nature"), "a sheet written before kinds");
    let sheets: Vec<bool> = bench.greffier.recordings().iter().map(|r| r.files.contains(&Role::Sheet)).collect();
    assert!(sheets.contains(&false), "one of them has no sheet: {sheets:?}");
    assert!(bench.greffier.recordings().iter().all(|r| r.kind == Kind::Meeting && r.unread_kind.is_none()));

    let old = Bench::on_old_fixtures();
    assert!(old.greffier.recordings().iter().all(|r| r.kind == Kind::Meeting), "and under its old names");
}

#[test]
fn a_captured_recording_is_a_meeting_and_its_sheet_says_so() {
    let mut bench = Bench::new();
    let id = bench.recording_to_process();
    assert_eq!(bench.recording(id).kind, Kind::Meeting);
    assert_eq!(nature(&bench, id).as_deref(), Some("nature: reunion"));
}

#[test]
fn a_kind_written_outside_the_app_is_taken_into_account() {
    let mut bench = Bench::on_fixtures();
    let id = bench.named_recording(RELEASE).id;
    for (line, kind) in [
        ("nature: session", Kind::Session),
        ("nature: reunion", Kind::Meeting),
        // As one writes it in French, or by hand.
        ("nature: Session # moi tout seul", Kind::Session),
        ("nature: \"Réunion\"", Kind::Meeting),
        ("nature:session", Kind::Session),
        ("nature:", Kind::Meeting),
    ] {
        write_in_sheet(&bench, RELEASE, line);
        assert_eq!(bench.greffier.rescan_folder(), [Event::RecordingReread(id)], "{line}");
        let r = bench.recording(id);
        assert_eq!((r.kind, r.unread_kind.as_deref()), (kind, None), "{line}");
        assert_eq!(r.title, "Revue de release", "{line}: the rest of the sheet is read");
        assert_eq!(r.speaker_name(0), Some("Alexandre"), "{line}");
    }
}

// --- Writing ---

#[test]
fn a_session_stays_one_through_every_write_of_its_sheet() {
    let mut bench = Bench::on_fixtures();
    write_in_sheet(&bench, RELEASE, "nature: session");
    bench.reopen();
    let id = bench.named_recording(RELEASE).id;
    let is_session = |bench: &Bench, after: &str| {
        assert_eq!(bench.recording(id).kind, Kind::Session, "{after}");
        assert_eq!(nature(bench, id).as_deref(), Some("nature: session"), "{after}");
    };
    is_session(&bench, "launch");

    bench.execute(Command::Pin { recording: id, pinned: true });
    is_session(&bench, "pin");
    assert_eq!(bench.greffier.rescan_folder(), [], "Greffier's own write is not a change made outside");
    bench.execute(Command::ChangeTitle { recording: id, title: "Essai du tableau".into() });
    is_session(&bench, "title");
    bench.execute(Command::Redo { recording: id, stage: greffier_core::Stage::Transcription });
    is_session(&bench, "queue");
    bench.advance_until(id, |s| *s == Status::Done);
    is_session(&bench, "processing");

    let name = bench.recording(id).folder_name.clone();
    bench.reopen();
    assert_eq!(bench.named_recording(&name).kind, Kind::Session, "next launch");
}

#[test]
fn a_trimmed_session_stays_one() {
    let mut bench = Bench::new();
    let file = media(&bench, "essai.mp4");
    let id = import(&mut bench, Import { kind: Kind::Session, find_end: false, ..Import::new(file, DateTime::new(2026, 11, 24, 13, 48), "Essai") });
    bench.execute(Command::Trim { recording: id, start: 0.0, end: 300.0 });
    bench.advance(3.0);
    assert!((bench.recording(id).duration - 300.0).abs() < 1.0, "trimmed: {}", bench.recording(id).duration);
    assert_eq!(bench.recording(id).kind, Kind::Session);
    assert_eq!(nature(&bench, id).as_deref(), Some("nature: session"));
}

#[test]
fn the_conversion_of_old_names_keeps_what_the_sheet_says() {
    for (line, kind) in [("nature: session", Kind::Session), ("nature: sesion", Kind::Meeting)] {
        let mut bench = Bench::on_old_fixtures();
        write_in_sheet(&bench, RELEASE, line);
        bench.reopen();
        let r = bench.named_recording(RELEASE);
        assert!(r.old_files.is_empty(), "converted");
        assert_eq!(r.kind, kind);
        assert_eq!(nature(&bench, r.id).as_deref(), Some(line), "the conversion leaves it as written");
    }
}

// --- What the sheet says is not a kind ---

#[test]
fn an_unknown_nature_reads_as_a_meeting_and_stays_in_the_sheet_until_it_is_corrected() {
    let mut bench = Bench::on_fixtures();
    let id = bench.named_recording(RELEASE).id;
    write_in_sheet(&bench, RELEASE, "nature: sesion");
    bench.greffier.rescan_folder();
    let r = bench.recording(id);
    assert_eq!((r.kind, r.unread_kind.as_deref()), (Kind::Meeting, Some("sesion")));
    assert_eq!((r.title.as_str(), r.status.clone(), r.speaker_name(0)), ("Revue de release", Status::Done, Some("Alexandre")), "the recording reads as before");

    // Greffier writes the sheet again and again: the user's word stays there.
    bench.execute(Command::Pin { recording: id, pinned: true });
    assert_eq!(nature(&bench, id).as_deref(), Some("nature: \"sesion\""));
    bench.execute(Command::Redo { recording: id, stage: greffier_core::Stage::Summary });
    bench.advance_until(id, |s| *s == Status::Done);
    assert_eq!(nature(&bench, id).as_deref(), Some("nature: \"sesion\""));
    let name = bench.recording(id).folder_name.clone();
    bench.reopen();
    let id = bench.named_recording(&name).id;
    assert_eq!(bench.recording(id).unread_kind.as_deref(), Some("sesion"), "next launch");

    // Corrected, it counts, and nothing of the old word is left.
    write_in_sheet(&bench, &name, "nature: \"session\"");
    bench.greffier.rescan_folder();
    assert_eq!((bench.recording(id).kind, bench.recording(id).unread_kind.as_deref()), (Kind::Session, None));
    bench.execute(Command::Pin { recording: id, pinned: false });
    assert_eq!(nature(&bench, id).as_deref(), Some("nature: session"));
}

#[test]
fn an_unknown_nature_is_written_back_whatever_it_holds() {
    let mut bench = Bench::on_fixtures();
    let id = bench.named_recording(RELEASE).id;
    for odd in ["solo: \"démo\" # 2", "[session]", "c:\\démo", "true"] {
        write_in_sheet(&bench, RELEASE, &format!("nature: {}", serde_json::to_string(odd).unwrap()));
        bench.greffier.rescan_folder();
        assert_eq!(bench.recording(id).unread_kind.as_deref(), Some(odd));
        for pinned in [true, false] {
            bench.execute(Command::Pin { recording: id, pinned });
            bench.reopen();
            assert_eq!(bench.named_recording(RELEASE).unread_kind.as_deref(), Some(odd), "{odd}");
        }
    }
}

// --- Import ---

#[test]
fn an_import_is_a_meeting_unless_it_says_otherwise() {
    let mut bench = Bench::new();
    let file = media(&bench, "essai.mp4");
    let proposed = bench.greffier.propose_import(std::slice::from_ref(&file)).unwrap();
    assert_eq!((proposed.kind, proposed.title.as_str()), (Kind::Meeting, "essai"));
    let meeting = import(&mut bench, proposed.clone());
    assert_eq!((bench.recording(meeting).kind, nature(&bench, meeting).as_deref()), (Kind::Meeting, Some("nature: reunion")));

    let session = import(&mut bench, Import { kind: Kind::Session, ..proposed });
    assert_eq!((bench.recording(session).kind, nature(&bench, session).as_deref()), (Kind::Session, Some("nature: session")));
    let name = bench.recording(session).folder_name.clone();
    bench.reopen();
    assert_eq!(bench.named_recording(&name).kind, Kind::Session);
}

#[test]
fn a_session_nobody_named_is_called_session() {
    let mut bench = Bench::new();
    // A file whose name says nothing but what a recordings folder adds to it.
    let file = media(&bench, "média.mp4");
    let mut proposed = bench.greffier.propose_import(std::slice::from_ref(&file)).unwrap();
    assert_eq!(proposed.title, "Réunion");
    proposed.set_kind(Kind::Session);
    assert_eq!(proposed.title, "Session", "the default title follows the kind");
    proposed.set_kind(Kind::Meeting);
    assert_eq!(proposed.title, "Réunion");
    let mut named = Import { title: "Essai".into(), ..proposed.clone() };
    named.set_kind(Kind::Session);
    assert_eq!(named.title, "Essai", "a title of its own stays");

    // Emptied in the import window.
    let id = import(&mut bench, Import { title: " ".into(), kind: Kind::Session, ..proposed });
    let r = bench.recording(id);
    assert_eq!(r.title, "Session");
    assert_eq!(read_folder_name(&r.folder_name).unwrap().1, "Session");
    assert!(r.is_untitled());
}

#[test]
fn a_default_title_is_no_title() {
    let mut bench = Bench::on_fixtures();
    let id = bench.named_recording("2026-11-19 15h30 - Réunion").id;
    assert!(bench.recording(id).is_untitled());
    bench.execute(Command::ChangeTitle { recording: id, title: "Session".into() });
    assert!(!bench.recording(id).is_untitled(), "a meeting called « Session » was named so");
    // A meeting nobody named, made a session in its sheet: still nobody's title.
    let other = "2026-11-18 09h15 - Réunion";
    let id = bench.named_recording(other).id;
    bench.execute(Command::Pin { recording: id, pinned: true });
    write_in_sheet(&bench, other, "nature: session");
    bench.greffier.rescan_folder();
    assert!(bench.recording(id).is_untitled());
}

#[test]
fn the_readable_transcription_names_the_kind() {
    let mut bench = Bench::on_fixtures();
    let id = bench.named_recording(RELEASE).id;
    write_in_sheet(&bench, RELEASE, "nature: session");
    bench.greffier.rescan_folder();
    bench.execute(Command::Pin { recording: id, pinned: true });
    let md = bench.read(&bench.greffier.folder().file(RELEASE, Role::ReadableTranscription));
    assert!(md.contains("\n\nSession du 2026-11-20 à 10h00, "), "{md}");
}

// --- Search ---

#[test]
fn the_search_for_agents_keeps_one_kind() {
    let mut bench = Bench::on_fixtures();
    let id = bench.named_recording(RELEASE).id;
    write_in_sheet(&bench, RELEASE, "nature: session");
    bench.greffier.rescan_folder();
    let found = |kind: Option<Kind>| -> Vec<RecordingId> {
        let mut ids: Vec<_> = bench.greffier.find(&SearchQuery { text: "release".into(), kind, ..SearchQuery::default() }).results.iter().map(|f| f.recording).collect();
        ids.dedup();
        ids
    };
    assert!(found(None).contains(&id));
    assert_eq!(found(Some(Kind::Session)), [id]);
    assert!(!found(Some(Kind::Meeting)).contains(&id));
}
