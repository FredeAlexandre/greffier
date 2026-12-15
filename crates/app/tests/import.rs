//! Importing a past recording by dropping its files on the window: the import window with what
//! the core proposes from the files, then processing now or later (cycle 1 QA, F1).

mod support;

use std::path::PathBuf;

use greffier::{App, Page};
use greffier_core::{Kind, RecordingId, Role, Stage, Status};
use rune::Runtime;
use support::*;

/// A sample recording's media and transcription, copied to a fresh folder (the originals are
/// not to move).
fn dropped_files() -> Vec<PathBuf> {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures/recordings-folder/2026-11-18 09h15 - Réunion");
    let folder = temp_folder();
    ["média.mp4", "transcription.json"]
        .map(|suffix| {
            let to = folder.join(format!("Point banc de test.{}", suffix.rsplit('.').next().expect("extension")));
            std::fs::copy(fixture.join(format!("2026-11-18 09h15 - Réunion - {suffix}")), &to).expect("copy");
            to
        })
        .to_vec()
}

/// Drops `files` in the middle of the window, then imports them as proposed. The new recording.
fn drop_and_import(rt: &mut Runtime<App>, files: &[PathBuf]) -> RecordingId {
    let before: Vec<RecordingId> = state(rt, |s| s.core.recordings().iter().map(|m| m.id).collect());
    rt.drop_files(files.to_vec(), Some((SIZE.0 / 2.0, SIZE.1 / 2.0)));
    settle(rt);
    assert!(state(rt, |s| s.import.is_some()), "the import window opens");
    wait_for_motion(rt);
    tap(rt, "import-ok");
    state(rt, |s| s.core.recordings().iter().map(|m| m.id).find(|id| !before.contains(id)).expect("a new recording"))
}

#[test]
fn dropped_files_are_imported_with_the_date_and_title_proposed_from_them() {
    let mut rt = app_on(demo_core());
    let files = dropped_files();
    let proposal = state(&mut rt, |s| s.core.propose_import(&files).expect("a proposal"));

    let id = drop_and_import(&mut rt, &files);

    state(&mut rt, |s| {
        let m = s.core.recording(id).expect("the imported recording");
        assert_eq!(m.start, proposal.start);
        assert_eq!(m.title, proposal.title);
        assert_eq!(m.completed_stage, Some(Stage::Transcription), "the dropped transcription came along");
        assert!(s.import.is_none());
        assert!(s.page == Page::Recording(id), "the imported recording opens");
        assert_eq!(s.process_imported, [id], "and we ask when to process it");
    });
}

/// Opens the import window on `files`, as a drop does.
fn drop_files(rt: &mut Runtime<App>, files: &[PathBuf]) {
    rt.drop_files(files.to_vec(), Some((SIZE.0 / 2.0, SIZE.1 / 2.0)));
    settle(rt);
    wait_for_motion(rt);
}

/// The segments of the window's « Nature »: the kinds in order.
const MEETING: &str = "import-kind/segment0";
const SESSION: &str = "import-kind/segment1";

fn pick(rt: &mut Runtime<App>, segment: &str) {
    let [x, y, w, h] = rect(rt, segment);
    click_at(rt, x + w / 2.0, y + h / 2.0);
}

fn draft(rt: &mut Runtime<App>) -> (Kind, String) {
    state(rt, |s| s.import.as_ref().map(|d| (d.import.kind, d.title.text.clone())).expect("the import window"))
}

#[test]
fn an_import_is_a_meeting_unless_session_is_picked() {
    let mut rt = app_on(demo_core());
    let meeting = drop_and_import(&mut rt, &dropped_files());
    assert_eq!(state(&mut rt, |s| s.core.recording(meeting).unwrap().kind), Kind::Meeting);
    wait_for_motion(&mut rt);
    tap(&mut rt, "import-later");
    wait_for_motion(&mut rt);

    drop_files(&mut rt, &dropped_files());
    pick(&mut rt, SESSION);
    assert_eq!(draft(&mut rt), (Kind::Session, "Point banc de test".into()), "a title taken from the files stays");
    // Adding a file does not undo the choice.
    let summary = temp_folder().join("bilan.md");
    std::fs::write(&summary, "# Bilan — Essai du tableau\n").unwrap();
    drop_files(&mut rt, &[summary]);
    assert_eq!(draft(&mut rt), (Kind::Session, "Essai du tableau".into()));
    tap(&mut rt, "import-ok");
    state(&mut rt, |s| {
        let m = s.core.recordings().iter().find(|m| m.title == "Essai du tableau").expect("imported");
        assert_eq!(m.kind, Kind::Session);
        let sheet = std::fs::read_to_string(s.core.folder().file(&m.folder_name, Role::Sheet)).unwrap();
        assert!(sheet.contains("\nnature: session\n"), "{sheet}");
    });
}

#[test]
fn the_default_title_follows_the_kind_and_a_typed_one_stays() {
    let mut rt = app_on(demo_core());
    // Named as in a recordings folder, without a title of its own.
    let file = temp_folder().join("média.mp4");
    std::fs::copy(&dropped_files()[0], &file).unwrap();
    drop_files(&mut rt, &[file]);
    assert_eq!(draft(&mut rt), (Kind::Meeting, "Réunion".into()));
    pick(&mut rt, SESSION);
    assert_eq!(draft(&mut rt), (Kind::Session, "Session".into()));
    pick(&mut rt, MEETING);
    assert_eq!(draft(&mut rt), (Kind::Meeting, "Réunion".into()));
    rt.update(|s, _| s.import.as_mut().unwrap().title = rune::TextEdit::new("Essai"));
    pick(&mut rt, SESSION);
    assert_eq!(draft(&mut rt), (Kind::Session, "Essai".into()));
}

#[test]
fn process_now_after_an_import_queues_the_stages_left() {
    let mut rt = app_on(demo_core());
    let id = drop_and_import(&mut rt, &dropped_files());
    wait_for_motion(&mut rt);

    tap(&mut rt, "import-now");

    state(&mut rt, |s| {
        assert!(s.process_imported.is_empty());
        assert_eq!(queued_at(&s.core.recording(id).expect("the recording").status), Some(Stage::Review), "the transcription is imported: the review is next");
    });
}

#[test]
fn process_later_after_an_import_leaves_the_recording_to_process() {
    let mut rt = app_on(demo_core());
    let id = drop_and_import(&mut rt, &dropped_files());
    wait_for_motion(&mut rt);

    tap(&mut rt, "import-later");

    state(&mut rt, |s| {
        assert!(s.process_imported.is_empty());
        assert_eq!(s.core.recording(id).expect("the recording").status, Status::ToProcess);
        assert!(!s.core.busy(), "nothing is processed");
    });
}

#[test]
fn a_file_greffier_does_not_import_is_refused_in_french() {
    let mut rt = app_on(demo_core());
    let notes = temp_folder().join("notes.txt");
    std::fs::write(&notes, "").expect("notes");
    rt.update(move |s, _| s.propose_import(std::slice::from_ref(&notes)));
    state(&mut rt, |s| {
        assert!(s.import.is_none());
        let toast = s.toast.as_ref().expect("a toast says why");
        assert_eq!(toast.text, "« notes.txt » : Greffier importe un média (vidéo ou audio), une transcription (.vtt, .srt, .json) et un bilan (.md).", "the UI stays French");
        assert!(toast.error);
    });
}
