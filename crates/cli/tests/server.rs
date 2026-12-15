//! The process's side of the protocol: each action turned into core commands on a live core
//! (fake adapters, a copy of the core's sample recordings), what the user typed resolved against
//! that core, and the responses.

mod common;

use std::path::PathBuf;

use common::{Temp, fixtures, long_media, media};
use greffier_cli::protocol::{Action, Done, Kind, LiveStatus, Request, Resolution, Response, Stage};
use greffier_cli::server::{self, Host};
use greffier_core::{Event, Greffier, RecordingId, PassageStatus, Status};

const RELEASE: &str = "2026-11-20 10h00 - Revue de release";

/// A host as the app will be: a core, and what the server hands back to it.
struct TestHost {
    core: Greffier,
    events: Vec<Event>,
    deleted: Vec<RecordingId>,
    windows: usize,
    _folder: Temp,
}

impl Host for TestHost {
    fn core(&mut self) -> &mut Greffier {
        &mut self.core
    }
    fn background(&self) -> bool {
        true
    }
    fn executed(&mut self, events: Vec<Event>) {
        self.events.extend(events);
    }
    fn deleted(&mut self, recording: RecordingId) {
        self.deleted.push(recording);
    }
    fn open_window(&mut self) {
        self.windows += 1;
    }
}

/// A core with fake adapters on a copy of the sample recordings: « Revue de release » (done,
/// three speakers, SPEAKER_02 merged into SPEAKER_00, three utterances, one passage to check,
/// two actions), and two recordings to process (2026-11-18 09h15, 2026-11-19 15h30).
fn host() -> TestHost {
    let folder = fixtures();
    let core = Greffier::open(&folder.0, greffier_core::demo::adapters());
    TestHost { core, events: vec![], deleted: vec![], windows: 0, _folder: folder }
}

impl TestHost {
    fn ask(&mut self, action: Action) -> Response {
        server::answer(self, Request::Execute(action))
    }
    fn ok(&mut self, action: Action) -> Done {
        match self.ask(action.clone()) {
            Response::Ok(done) => done,
            other => panic!("{action:?}: {other:?}"),
        }
    }
    fn refused(&mut self, action: Action) -> String {
        match self.ask(action.clone()) {
            Response::Error { message } => message,
            other => panic!("{action:?} should fail: {other:?}"),
        }
    }
    fn named(&self, folder_name: &str) -> &greffier_core::Recording {
        self.core.recordings().iter().find(|m| m.folder_name == folder_name).unwrap_or_else(|| panic!("no {folder_name}"))
    }
    fn release(&self) -> &greffier_core::Recording {
        self.core.recordings().iter().find(|m| m.title == "Revue de release" || m.folder_name.starts_with("2026-11-20 10h00")).expect("release")
    }
    fn folder(&self) -> PathBuf {
        self.core.folder().root().to_path_buf()
    }
}

fn s(x: &str) -> String {
    x.to_string()
}

// --- Hello, status, window ---

#[test]
fn hello_says_who_answers() {
    let mut h = host();
    let Response::Hello(hello) = server::answer(&mut h, Request::Hello) else { panic!("hello") };
    assert_eq!(hello.version, greffier_cli::protocol::VERSION);
    assert_eq!(hello.pid, std::process::id());
    assert_eq!(hello.recordings_folder, Some(h.folder().canonicalize().unwrap()));
    assert!(hello.background);
}

#[test]
fn open_window_goes_to_the_host() {
    let mut h = host();
    assert!(matches!(server::answer(&mut h, Request::OpenWindow), Response::Ok(_)));
    assert_eq!(h.windows, 1);
}

#[test]
fn status_gives_the_queue_with_ranks_progress_and_time_remaining() {
    let mut h = host();
    let Response::Status(idle) = server::answer(&mut h, Request::Status { recording: None }) else { panic!() };
    assert!(!idle.busy);
    assert!(idle.recordings.is_empty());
    h.ok(Action::Process { recording: s("2026-11-19"), speakers: None });
    h.ok(Action::Process { recording: s("2026-11-18"), speakers: None });
    h.core.advance(1.0);
    let Response::Status(live) = server::answer(&mut h, Request::Status { recording: None }) else { panic!() };
    assert!(live.busy);
    let identifiers: Vec<_> = live.recordings.iter().map(|m| m.identifier.clone().unwrap()).collect();
    assert_eq!(identifiers, ["2026-11-19-1530", "2026-11-18-0915"], "queue order");
    let (first, second) = (&live.recordings[0], &live.recordings[1]);
    assert!(matches!(first.status, LiveStatus::Running { stage: Stage::Transcription, progress } if progress > 0.0));
    assert_eq!((first.rank, second.rank), (Some(1), Some(2)));
    // Its transcription is done: it resumes at the review.
    assert_eq!(second.status, LiveStatus::Pending { stage: Stage::Review });
    assert!(second.time_remaining.unwrap() > first.time_remaining.unwrap());
    assert_eq!(first.folder_name, "2026-11-19 15h30 - Réunion");
    let wire = greffier_cli::protocol::encode(&Response::Status(live.clone()));
    assert!(wire.contains("\"identifier\":\"2026-11-19-1530\"") && !wire.contains("\"id\""), "{wire}");
}

#[test]
fn status_of_a_recording_gives_it_even_out_of_the_queue() {
    let mut h = host();
    let Response::Status(snapshot) = server::answer(&mut h, Request::Status { recording: Some(s("2026-11-20")) }) else { panic!() };
    assert_eq!(snapshot.recordings.len(), 1);
    assert_eq!(snapshot.recordings[0].status, LiveStatus::Done);
    assert_eq!(snapshot.recordings[0].title, "Revue de release");
    assert_eq!(snapshot.recordings[0].rank, None);
    let Response::Error { message } = server::answer(&mut h, Request::Status { recording: Some(s("2025")) }) else { panic!() };
    assert_eq!(message, "recording not found: \"2025\"");
}

// --- Recordings ---

#[test]
fn a_recording_is_named_by_identifier_folder_name_or_date() {
    let mut h = host();
    for name in ["2026-11-20-1000", RELEASE, "2026-11-20", "2026-11-20-1"] {
        let done = h.ok(Action::Rename { recording: s(name), title: s("Revue de release") });
        assert_eq!(done.recording.as_deref(), Some("2026-11-20-1000"), "{name}");
    }
    assert_eq!(h.refused(Action::Stop { recording: s("2026-12-01") }), "recording not found: \"2026-12-01\"");
    let ambiguous = h.refused(Action::Stop { recording: s("2026-11") });
    assert!(ambiguous.starts_with("several recordings match \"2026-11\":"), "{ambiguous}");
    assert!(ambiguous.contains("\n2026-11-20-1000 · Revue de release"), "titles of the live recordings: {ambiguous}");
}

/// Adds a recording folder behind the core's back (the Finder, an agent), as the folder watcher has
/// not reported yet: a media alone.
fn add_behind_the_core(h: &TestHost, folder_name: &str) {
    let dir = h.folder().join(folder_name);
    std::fs::create_dir_all(&dir).unwrap();
    let media = h.folder().join("2026-11-19 15h30 - Réunion/2026-11-19 15h30 - Réunion - média.mp4");
    std::fs::copy(media, dir.join(format!("{folder_name} - média.mp4"))).unwrap();
}

#[test]
fn a_recording_is_named_against_the_folder_as_it_is_now() {
    let mut h = host();
    // « Alpha » comes before « Réunion » in the same minute: it takes 2026-11-19-1530, as `list`
    // shows it, and « Réunion » becomes 2026-11-19-1530-2.
    add_behind_the_core(&h, "2026-11-19 15h30 - Alpha");
    let done = h.ok(Action::Rename { recording: s("2026-11-19-1530"), title: s("Renommée") });
    assert_eq!(done.folder_name.as_deref(), Some("2026-11-19 15h30 - Renommée"));
    assert!(!h.folder().join("2026-11-19 15h30 - Alpha").exists(), "Alpha was renamed");
    assert!(h.folder().join("2026-11-19 15h30 - Réunion").is_dir(), "the other recording of that minute is left alone");
    assert!(h.events.iter().any(|e| matches!(e, Event::RecordingAppeared(_))), "the rescan's events go to the host: {:?}", h.events);
}

#[test]
fn the_status_reads_the_folder_as_it_is_now() {
    let mut h = host();
    add_behind_the_core(&h, "2026-11-19 15h30 - Alpha");
    let Response::Status(snapshot) = server::answer(&mut h, Request::Status { recording: Some(s("2026-11-19-1530")) }) else { panic!() };
    assert_eq!(snapshot.recordings[0].folder_name, "2026-11-19 15h30 - Alpha");
}

#[test]
fn a_path_names_a_recording_only_inside_the_recordings_folder() {
    let mut h = host();
    let inside = h.folder().join(RELEASE);
    assert_eq!(h.ok(Action::Rename { recording: inside.to_string_lossy().into(), title: s("Revue") }).recording.as_deref(), Some("2026-11-20-1000"));
    let elsewhere = Temp::new();
    let path = elsewhere.0.join("2026-11-20 10h00 - Revue");
    let message = h.refused(Action::Rename { recording: path.to_string_lossy().into(), title: s("Autre") });
    assert_eq!(message, format!("recording not found: \"{}\" (not in the recordings folder {})", path.display(), h.folder().canonicalize().unwrap().display()));
}

#[test]
fn rename_renames_the_folder_and_gives_the_identifier() {
    let mut h = host();
    let done = h.ok(Action::Rename { recording: s("2026-11-20"), title: s("Revue de la release 1.4") });
    assert_eq!(done.message, "2026-11-20-1000 · renamed: Revue de la release 1.4");
    assert_eq!(done.folder_name.as_deref(), Some("2026-11-20 10h00 - Revue de la release 1.4"));
    assert!(h.folder().join("2026-11-20 10h00 - Revue de la release 1.4").is_dir());
    assert!(!h.folder().join(RELEASE).exists());
    assert_eq!(h.refused(Action::Rename { recording: s("2026-11-20"), title: s("  ") }), "the title is empty");
}

// --- Processing ---

#[test]
fn process_queues_the_recording_with_its_speaker_count() {
    let mut h = host();
    let done = h.ok(Action::Process { recording: s("2026-11-19"), speakers: Some(3) });
    assert_eq!(done.message, "2026-11-19-1530 · queued: Transcription");
    let m = h.named("2026-11-19 15h30 - Réunion");
    assert_eq!(m.status, Status::Pending(greffier_core::Stage::Transcription));
    assert_eq!(m.speaker_count, Some(3));
    assert_eq!(h.refused(Action::Process { recording: s("2026-11-20"), speakers: Some(2) }), "the recording is already processed (greffier redo to redo a stage)");
    assert_eq!(h.refused(Action::Process { recording: s("2026-11-19"), speakers: None }), "the recording is already in the queue");
    assert_eq!(h.release().speaker_count, Some(3), "a refused process changes no speaker count");
}

#[test]
fn redo_queues_from_the_stage() {
    let mut h = host();
    let done = h.ok(Action::Redo { recording: s("2026-11-20"), stage: Stage::Review });
    assert_eq!(done.message, "2026-11-20-1000 · queued: Review");
    assert_eq!(h.release().status, Status::Pending(greffier_core::Stage::Review));
    assert_eq!(h.refused(Action::Redo { recording: s("2026-11-20"), stage: Stage::Summary }), "the recording is already in the queue");
    assert_eq!(h.refused(Action::Redo { recording: s("2026-11-19"), stage: Stage::Summary }), "the earlier stages are not done");
}

#[test]
fn stop_takes_the_recording_out_of_the_queue() {
    let mut h = host();
    h.ok(Action::Process { recording: s("2026-11-19"), speakers: None });
    h.core.advance(0.5);
    let done = h.ok(Action::Stop { recording: s("2026-11-19") });
    assert_eq!(done.message, "2026-11-19-1530 · processing stopped");
    assert_eq!(h.named("2026-11-19 15h30 - Réunion").status, Status::ToProcess);
    assert!(!h.core.busy());
    assert_eq!(h.refused(Action::Stop { recording: s("2026-11-19") }), "the recording is not being processed");
}

// --- Speakers ---

#[test]
fn a_speaker_is_named_by_index_label_or_displayed_name() {
    let mut h = host();
    let done = h.ok(Action::NameSpeaker { recording: s("2026-11-20"), speaker: s("1"), name: s("Khalid") });
    assert_eq!(done.message, "2026-11-20-1000 · SPEAKER_01: Khalid");
    assert_eq!(h.release().speakers[1].name.as_deref(), Some("Khalid"));
    h.ok(Action::NameSpeaker { recording: s("2026-11-20"), speaker: s("SPEAKER_01"), name: s("Jérôme") });
    assert_eq!(h.release().speakers[1].name.as_deref(), Some("Jérôme"));
    // Case and accents do not count.
    h.ok(Action::NameSpeaker { recording: s("2026-11-20"), speaker: s("jerome"), name: s("Khalid") });
    assert_eq!(h.release().speakers[1].name.as_deref(), Some("Khalid"));
    // SPEAKER_02 is merged into SPEAKER_00: « Alexandre » is a single voice.
    h.ok(Action::NameSpeaker { recording: s("2026-11-20"), speaker: s("ALEXANDRE"), name: s("Alex") });
    assert_eq!(h.release().speakers[0].name.as_deref(), Some("Alex"));
}

#[test]
fn a_proposed_name_names_its_speaker_without_its_question_mark() {
    let mut h = host();
    // SPEAKER_01 is displayed « Khalid ? ».
    h.ok(Action::NameSpeaker { recording: s("2026-11-20"), speaker: s("Khalid"), name: s("Khalid") });
    assert_eq!(h.release().speakers[1].name.as_deref(), Some("Khalid"));
    h.ok(Action::NameSpeaker { recording: s("2026-11-20"), speaker: s("Khalid ?"), name: s("Pablo") });
    assert_eq!(h.release().speakers[1].name.as_deref(), Some("Pablo"));
}

#[test]
fn an_unknown_or_ambiguous_speaker_is_refused() {
    let mut h = host();
    let unknown = h.refused(Action::NameSpeaker { recording: s("2026-11-20"), speaker: s("Bob"), name: s("X") });
    assert_eq!(unknown, "speaker not found: \"Bob\" (index, label SPEAKER_00 or displayed name)");
    assert!(h.refused(Action::NameSpeaker { recording: s("2026-11-20"), speaker: s("7"), name: s("X") }).starts_with("speaker not found: \"7\""));
    h.ok(Action::SplitSpeaker { recording: s("2026-11-20"), speaker: s("2") });
    h.ok(Action::NameSpeaker { recording: s("2026-11-20"), speaker: s("2"), name: s("Alexandre") });
    let ambiguous = h.refused(Action::NameSpeaker { recording: s("2026-11-20"), speaker: s("Alexandre"), name: s("X") });
    assert_eq!(ambiguous, "several speakers match \"Alexandre\": SPEAKER_00, SPEAKER_02");
    assert_eq!(h.refused(Action::NameSpeaker { recording: s("2026-11-20"), speaker: s("0"), name: s(" ") }), "the name is empty");
}

#[test]
fn speakers_merge_and_split() {
    let mut h = host();
    let done = h.ok(Action::MergeSpeaker { recording: s("2026-11-20"), speaker: s("SPEAKER_01"), into: s("Alexandre") });
    assert_eq!(done.message, "2026-11-20-1000 · SPEAKER_01 merged into SPEAKER_00");
    assert_eq!(h.release().speakers[1].merged_into, Some(0));
    assert_eq!(h.refused(Action::MergeSpeaker { recording: s("2026-11-20"), speaker: s("1"), into: s("0") }), "these two speakers are already the same voice");
    let done = h.ok(Action::SplitSpeaker { recording: s("2026-11-20"), speaker: s("1") });
    assert_eq!(done.message, "2026-11-20-1000 · SPEAKER_01 split");
    assert_eq!(h.release().speakers[1].merged_into, None);
    assert_eq!(h.refused(Action::SplitSpeaker { recording: s("2026-11-20"), speaker: s("1") }), "this speaker is not merged");
}

// --- Transcription ---

#[test]
fn an_utterance_is_named_by_number_or_instant() {
    let mut h = host();
    let done = h.ok(Action::Correct { recording: s("2026-11-20"), utterance: s("#2"), text: s("Oui, si la recette passe jeudi.") });
    assert_eq!(done.message, "2026-11-20-1000 · utterance #2 corrected");
    assert_eq!(h.release().utterances[1].text, "Oui, si la recette passe jeudi.");
    h.ok(Action::Correct { recording: s("2026-11-20"), utterance: s("1"), text: s("Bonjour Khalid, on publie la release mardi ?") });
    assert_eq!(h.release().utterances[0].text, "Bonjour Khalid, on publie la release mardi ?");
    // 0:00:03 is in the second utterance (2.0 to 3.5).
    h.ok(Action::Correct { recording: s("2026-11-20"), utterance: s("0:00:03"), text: s("Oui, si la recette passe lundi.") });
    assert_eq!(h.release().utterances[1].text, "Oui, si la recette passe lundi.");
}

#[test]
fn an_unknown_utterance_is_refused() {
    let mut h = host();
    let correct = |u: &str| Action::Correct { recording: s("2026-11-20"), utterance: s(u), text: s("x") };
    assert_eq!(h.refused(correct("#9")), "utterance not found: \"#9\" (number from 1 to 3, or instant h:mm:ss)");
    assert_eq!(h.refused(correct("0")), "utterance not found: \"0\" (number from 1 to 3, or instant h:mm:ss)");
    assert_eq!(h.refused(correct("0:00:04")), "no utterance at 0:00:04");
    assert_eq!(h.refused(correct("bof")), "utterance not found: \"bof\" (number from 1 to 3, or instant h:mm:ss)");
    let overlap = h.refused(Action::Correct { recording: s("2026-11-20"), utterance: s("3"), text: s("Je préviens la hotline demain.") });
    assert_eq!(overlap, "this text is in a passage to check: resolve the passage instead");
    let empty = h.refused(Action::Correct { recording: s("2026-11-20"), utterance: s("1"), text: s(" ") });
    assert_eq!(empty, "an utterance cannot be empty");
}

#[test]
fn passages_are_resolved() {
    let mut h = host();
    let resolve = |r: Resolution| Action::Resolve { recording: s("2026-11-20"), passage: s("#1"), resolution: r };
    let done = h.ok(resolve(Resolution::Accept));
    assert_eq!(done.message, "2026-11-20-1000 · passage #1: hypothesis accepted");
    assert_eq!(h.release().passages[0].status, PassageStatus::HypothesisAccepted);
    assert_eq!(h.release().utterances[2].text, "Je préviens l'équipe support demain.");
    assert_eq!(h.ok(resolve(Resolution::Reopen)).message, "2026-11-20-1000 · passage #1: reopened");
    assert_eq!(h.ok(resolve(Resolution::Keep)).message, "2026-11-20-1000 · passage #1: original kept");
    h.ok(resolve(Resolution::Reopen));
    assert_eq!(h.refused(resolve(Resolution::Correct(s(" ")))), "the correction is empty");
    assert_eq!(h.ok(resolve(Resolution::Correct(s("la hotline")))).message, "2026-11-20-1000 · passage #1: corrected");
    assert_eq!(h.release().utterances[2].text, "Je préviens la hotline demain.");
    let unknown = h.refused(Action::Resolve { recording: s("2026-11-20"), passage: s("2"), resolution: Resolution::Keep });
    assert_eq!(unknown, "passage not found: \"2\" (number from 1 to 1)");
    let none = h.refused(Action::Resolve { recording: s("2026-11-19"), passage: s("1"), resolution: Resolution::Keep });
    assert_eq!(none, "no passages to check in 2026-11-19-1530");
}

// --- Summary ---

#[test]
fn actions_are_checked_and_unchecked() {
    let mut h = host();
    let done = h.ok(Action::CheckAction { recording: s("2026-11-20"), action: s("1"), done: true });
    assert_eq!(done.message, "2026-11-20-1000 · action #1 checked");
    let boxes = greffier_core::summary::checkboxes(&h.release().summary);
    assert!(boxes[0].0 && boxes[1].0);
    let done = h.ok(Action::CheckAction { recording: s("2026-11-20"), action: s("#2"), done: false });
    assert_eq!(done.message, "2026-11-20-1000 · action #2 unchecked");
    assert!(!greffier_core::summary::checkboxes(&h.release().summary)[1].0);
    let summary = std::fs::read_to_string(h.folder().join(RELEASE).join(format!("{RELEASE} - bilan.md"))).unwrap();
    assert!(summary.contains("- [x] **Alexandre**") && summary.contains("- [ ] **Khalid**"), "{summary}");
    assert_eq!(h.refused(Action::CheckAction { recording: s("2026-11-20"), action: s("3"), done: true }), "action not found: \"3\" (number from 1 to 2)");
}

// --- Pin ---

#[test]
fn pin_and_unpin_change_the_live_recording() {
    let mut h = host();
    let done = h.ok(Action::Pin { recording: s("2026-11-20"), pinned: true });
    assert_eq!(done.message, "2026-11-20-1000 · pinned");
    assert!(h.release().pinned);
    let done = h.ok(Action::Pin { recording: s("2026-11-20"), pinned: false });
    assert_eq!(done.message, "2026-11-20-1000 · unpinned");
    assert!(!h.release().pinned);
    assert_eq!(h.refused(Action::Pin { recording: s("2025"), pinned: true }), "recording not found: \"2025\"");
}

#[test]
fn the_wire_format_of_pin() {
    let pin = greffier_cli::protocol::Request::Execute(Action::Pin { recording: s("2026-11-20"), pinned: true });
    assert_eq!(greffier_cli::protocol::encode(&pin), "{\"execute\":{\"pin\":{\"recording\":\"2026-11-20\",\"pinned\":true}}}\n");
}

// --- Delete ---

#[test]
fn delete_trashes_the_recording_and_tells_the_host() {
    let mut h = host();
    let id = h.release().id;
    let done = h.ok(Action::Delete { recording: s("2026-11-20") });
    assert_eq!(done.message, "2026-11-20-1000 · moved to the trash");
    assert!(!h.folder().join(RELEASE).exists());
    assert!(h.core.recording(id).is_none());
    assert_eq!(h.deleted, [id]);
}

#[test]
fn a_refusing_trash_is_said_in_english_with_its_own_message() {
    let folder = fixtures();
    let adapters = greffier_core::adapters::Adapters { trash: Box::new(greffier_core::fake::FakeTrash::new().broken("Volume en lecture seule.")), ..greffier_core::demo::adapters() };
    let core = Greffier::open(&folder.0, adapters);
    let mut h = TestHost { core, events: vec![], deleted: vec![], windows: 0, _folder: folder };
    let refused = h.refused(Action::Delete { recording: s("2026-11-20") });
    assert_eq!(refused, format!("\"{RELEASE}\" could not be moved to the trash: Volume en lecture seule."), "the trash's own message, as it gave it");
    assert!(h.folder().join(RELEASE).exists());
    assert!(h.deleted.is_empty());
}

// --- Import ---

#[test]
fn import_adds_the_recording_and_queues_it() {
    let mut h = host();
    let (outside, file) = media();
    let done = h.ok(Action::Import { files: vec![file.clone()], title: Some(s("Point client")), kind: Kind::Meeting, speakers: Some(2), process: true });
    let id = done.recording.clone().expect("identifier");
    let name = done.folder_name.clone().expect("folder");
    assert!(name.ends_with(" - Point client"), "{name}");
    assert_eq!(done.message, format!("{id} · imported, queued: Transcription"));
    let m = h.named(&name);
    assert_eq!(m.status, Status::Pending(greffier_core::Stage::Transcription));
    assert_eq!(m.speaker_count, Some(2));
    assert!(file.exists(), "the original stays");
    assert!(h.events.iter().any(|e| matches!(e, Event::RecordingImported(_))), "events go to the host: {:?}", h.events);
    drop(outside);
}

#[test]
fn import_without_processing_leaves_it_to_process() {
    let mut h = host();
    let (_outside, file) = media();
    let done = h.ok(Action::Import { files: vec![file], title: None, kind: Kind::Meeting, speakers: None, process: false });
    assert_eq!(done.message, format!("{} · imported", done.recording.clone().unwrap()));
    assert_eq!(h.named(&done.folder_name.unwrap()).status, Status::ToProcess);
    assert!(!h.core.busy());
}

#[test]
fn import_of_a_long_recording_queues_it_at_once_without_a_trim_proposal() {
    // The command line asked to process: Greffier does not hold the recording for a trim nobody
    // would see from here.
    let mut h = host();
    let (_outside, file) = long_media();
    let done = h.ok(Action::Import { files: vec![file], title: None, kind: Kind::Meeting, speakers: None, process: true });
    assert_eq!(done.message, format!("{} · imported, queued: Transcription", done.recording.clone().unwrap()));
    let m = h.named(&done.folder_name.unwrap());
    assert_eq!(m.status, Status::Pending(greffier_core::Stage::Transcription));
    assert_eq!(h.core.trim(m.id), None);
}

#[test]
fn import_of_a_long_recording_without_processing_leaves_it_to_process_untouched() {
    // A windowless process may quit before anyone sees a proposal: the command line's import
    // never looks for the end. The recording waits « à traiter »; « Recadrer… » in the window
    // trims it, and processing it from here queues the whole recording.
    let mut h = host();
    let (_outside, file) = long_media();
    let done = h.ok(Action::Import { files: vec![file], title: None, kind: Kind::Meeting, speakers: None, process: false });
    let (id, identifier) = (h.named(done.folder_name.as_deref().unwrap()).id, done.recording.clone().unwrap());
    assert_eq!(done.message, format!("{identifier} · imported"));
    assert_eq!(h.core.trim(id), None);
    assert!(!h.core.busy(), "nothing keeps the process up");
    h.ok(Action::Process { recording: identifier, speakers: None });
    assert_eq!(h.core.recording(id).unwrap().status, Status::Pending(greffier_core::Stage::Transcription));
}

#[test]
fn import_of_a_session_is_one_and_is_called_session_for_want_of_a_title() {
    let mut h = host();
    let outside = Temp::new();
    let file = outside.0.join("média.mp4");
    std::fs::copy(media().1, &file).unwrap();
    let import = |title: Option<&str>, kind: Kind| Action::Import { files: vec![file.clone()], title: title.map(s), kind, speakers: None, process: false };
    for (title, kind, named) in [(None, Kind::Session, "Session"), (None, Kind::Meeting, "Réunion"), (Some("Essai"), Kind::Session, "Essai")] {
        let done = h.ok(import(title, kind));
        let m = h.named(&done.folder_name.unwrap());
        assert_eq!((m.kind, m.title.as_str()), (kind.into(), named));
    }
    let wire = greffier_cli::protocol::encode(&Request::Execute(Action::Import { files: vec![PathBuf::from("/a.mp4")], title: None, kind: Kind::Session, speakers: None, process: true }));
    assert_eq!(wire, "{\"execute\":{\"import\":{\"files\":[\"/a.mp4\"],\"title\":null,\"kind\":\"session\",\"speakers\":null,\"process\":true}}}\n");
}

#[test]
fn status_says_the_kind() {
    let mut h = host();
    let Response::Status(snapshot) = server::answer(&mut h, Request::Status { recording: Some(s("2026-11-20")) }) else { panic!() };
    assert_eq!(snapshot.recordings[0].kind, Kind::Meeting);
    let sheet = h.folder().join(RELEASE).join(format!("{RELEASE} - fiche.md"));
    let md = std::fs::read_to_string(&sheet).unwrap();
    std::fs::write(&sheet, md.replacen("statut:", "nature: session\nstatut:", 1)).unwrap();
    let Response::Status(snapshot) = server::answer(&mut h, Request::Status { recording: Some(s("2026-11-20")) }) else { panic!() };
    assert_eq!(snapshot.recordings[0].kind, Kind::Session, "edited outside, read again");
}

#[test]
fn import_of_something_else_is_refused() {
    let mut h = host();
    let message = h.refused(Action::Import { files: vec![PathBuf::from("/tmp/notes.txt")], title: None, kind: Kind::Meeting, speakers: None, process: true });
    assert_eq!(message, "\"notes.txt\": Greffier imports a medium (video or audio), a transcription (.vtt, .srt, .json) and a summary (.md).");
    let (_outside, file) = media();
    let empty = h.refused(Action::Import { files: vec![file], title: Some(s(" ")), kind: Kind::Meeting, speakers: None, process: true });
    assert_eq!(empty, "the title is empty");
}

#[test]
fn the_host_receives_the_events_of_each_action() {
    let mut h = host();
    h.ok(Action::Rename { recording: s("2026-11-20"), title: s("Revue") });
    h.ok(Action::Process { recording: s("2026-11-19"), speakers: None });
    assert!(h.deleted.is_empty());
    // Commands that produce no event leave the host's list as is; the server never invents any.
    assert!(h.events.iter().all(|e| !matches!(e, Event::RecordingImported(_))));
}
