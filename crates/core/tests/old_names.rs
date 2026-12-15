//! The names files had before ADR 0008 (`… - réunion.md`, `… - enregistrement.mp4`, the sheet's
//! `sessions:` key): read as the current ones, and converted by the Greffier process without ever
//! losing, replacing or renaming under use one of the user's files.

mod bench;

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use bench::{Bench, adapters, set_modified};
use greffier_core::adapters::Adapters;
use greffier_core::fake::FakeTrash;
use greffier_core::folder::OldFile;
use greffier_core::trim::TrimState;
use greffier_core::{Command, Event, Greffier, Recording, RecordingId, Role, Stage, Status};

/// Every file; its summary and its sheet.
const RELEASE: &str = "2026-11-20 10h00 - Revue de release";
/// Its media alone.
const MEDIA_ONLY: &str = "2026-11-19 15h30 - Réunion";

fn path(bench: &Bench, name: &str, suffix: &str) -> PathBuf {
    bench.folder.join(name).join(format!("{name} - {suffix}"))
}

/// The suffixes of the files in a recording's folder, sorted.
fn suffixes(bench: &Bench, name: &str) -> Vec<String> {
    let prefix = format!("{name} - ");
    let mut v: Vec<String> = std::fs::read_dir(bench.folder.join(name)).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).map(|f| f.strip_prefix(&prefix).unwrap_or(&f).to_string()).collect();
    v.sort();
    v
}

const OLD: [&str; 5] = ["bilan.md", "enregistrement.mp4", "réunion.md", "transcription.json", "transcription.md"];
const CURRENT: [&str; 5] = ["bilan.md", "fiche.md", "média.mp4", "transcription.json", "transcription.md"];

/// Every file under `root`: path, content, modification date and inode.
fn snapshot(root: &Path) -> Vec<(PathBuf, Vec<u8>, SystemTime, u64)> {
    let mut files = Vec::new();
    for e in std::fs::read_dir(root).unwrap().flatten() {
        if e.path().is_dir() {
            files.extend(snapshot(&e.path()));
        } else {
            let m = e.metadata().unwrap();
            files.push((e.path(), std::fs::read(e.path()).unwrap(), m.modified().unwrap(), m.ino()));
        }
    }
    files.sort();
    files
}

fn recordings(bench: &Bench) -> Vec<Recording> {
    bench.greffier.recordings().to_vec()
}

/// The recordings without what says which names their files bear.
fn contents(bench: &Bench) -> Vec<Recording> {
    recordings(bench).into_iter().map(|r| Recording { old_files: vec![], ..r }).collect()
}

fn just_written(file: &Path) {
    set_modified(file, SystemTime::now());
}

fn long_ago(file: &Path) {
    set_modified(file, SystemTime::now() - Duration::from_secs(3600));
}

// --- Launch ------------------------------------------------------------------------------------

#[test]
fn a_launch_gives_every_recording_its_current_names_and_changes_nothing_else() {
    let expected = Bench::on_fixtures();
    let mut bench = Bench::on_old_fixtures();
    assert_eq!(suffixes(&bench, RELEASE), OLD);
    assert_eq!(contents(&bench), recordings(&expected), "read the same under the old names");
    let media = std::fs::metadata(path(&bench, RELEASE, "enregistrement.mp4")).unwrap();

    bench.reopen();

    assert_eq!(suffixes(&bench, RELEASE), CURRENT);
    assert_eq!(suffixes(&bench, MEDIA_ONLY), ["média.mp4"], "no sheet is made up");
    assert_eq!(suffixes(&bench, "2026-11-18 09h15 - Réunion"), ["média.mp4", "transcription.json"]);
    assert_eq!(recordings(&bench), recordings(&expected));
    for suffix in CURRENT {
        assert_eq!(std::fs::read(path(&bench, RELEASE, suffix)).unwrap(), std::fs::read(path(&expected, RELEASE, suffix)).unwrap(), "{suffix}: as Greffier writes it today");
    }
    let renamed = std::fs::metadata(path(&bench, RELEASE, "média.mp4")).unwrap();
    assert_eq!((renamed.ino(), renamed.modified().unwrap()), (media.ino(), media.modified().unwrap()), "the same file, renamed: neither copied nor touched");
}

#[test]
fn converting_twice_changes_nothing_more() {
    let mut bench = Bench::on_old_fixtures();
    bench.reopen();
    let converted = snapshot(&bench.folder);
    bench.reopen();
    assert_eq!(bench.greffier.rescan_folder(), []);
    assert_eq!(snapshot(&bench.folder), converted);
}

#[test]
fn an_imported_audio_keeps_its_extension() {
    let mut bench = Bench::on_old_fixtures();
    let old = path(&bench, RELEASE, "enregistrement.m4a");
    std::fs::rename(path(&bench, RELEASE, "enregistrement.mp4"), &old).unwrap();
    let sheet = path(&bench, RELEASE, "réunion.md");
    std::fs::write(&sheet, bench.read(&sheet).replace("enregistrement.mp4", "enregistrement.m4a")).unwrap();

    bench.reopen();

    assert_eq!(bench.greffier.folder().media(RELEASE), Some(path(&bench, RELEASE, "média.m4a")));
    assert!(!old.exists());
    let sheet = bench.read(&path(&bench, RELEASE, "fiche.md"));
    assert!(sheet.contains(&format!("- [Média](<{RELEASE} - média.m4a>)")), "{sheet}");
}

#[test]
fn opening_to_read_converts_nothing() {
    let bench = Bench::on_old_fixtures();
    let before = snapshot(&bench.folder);
    let reader = Greffier::open(&bench.folder, adapters());
    assert_eq!(reader.recordings().len(), 3);
    assert!(reader.recordings().iter().all(|r| r.files.contains(&Role::Media)));
    assert_eq!(snapshot(&bench.folder), before);
}

// --- Never replacing a file -----------------------------------------------------------------------

#[test]
fn a_file_already_under_the_current_name_is_read_and_the_old_one_is_left_and_reported() {
    let mut bench = Bench::on_old_fixtures();
    let (old_sheet, old_media) = (path(&bench, RELEASE, "réunion.md"), path(&bench, RELEASE, "enregistrement.mp4"));
    let (sheet, media) = (path(&bench, RELEASE, "fiche.md"), path(&bench, RELEASE, "média.mp4"));
    std::fs::write(&sheet, bench.read(&old_sheet).replace("titre: \"Revue de release\"", "titre: \"La fiche actuelle\"")).unwrap();
    std::fs::write(&media, b"another media").unwrap();
    let before = [&old_sheet, &old_media, &media].map(|f| std::fs::read(f).unwrap());

    bench.reopen();

    let r = bench.named_recording(RELEASE);
    let id = r.id;
    assert_eq!(r.title, "La fiche actuelle");
    assert_eq!(bench.greffier.folder().media(RELEASE), Some(media.clone()));
    let left = [(Role::Sheet, "réunion.md"), (Role::Media, "enregistrement.mp4")].map(|(role, suffix)| OldFile { role, suffix: suffix.into(), read: false });
    assert_eq!(r.old_files, left, "what is left unread is said");
    // Neither the rescans nor Greffier's own writes touch them.
    bench.greffier.rescan_folder();
    bench.execute(Command::Pin { recording: id, pinned: true });
    assert_eq!([&old_sheet, &old_media, &media].map(|f| std::fs::read(f).unwrap()), before);

    // A new title takes them along.
    bench.execute(Command::ChangeTitle { recording: id, title: "Autre titre".into() });
    let name = bench.recording(id).folder_name.clone();
    assert_eq!(std::fs::read(path(&bench, &name, "enregistrement.mp4")).unwrap(), before[1]);
    assert_eq!(bench.recording(id).old_files, left);
}

#[test]
fn an_old_media_next_to_a_current_one_of_another_kind_is_left_too() {
    let mut bench = Bench::on_old_fixtures();
    std::fs::write(path(&bench, RELEASE, "média.wav"), b"the sound").unwrap();
    bench.reopen();
    assert_eq!(bench.greffier.folder().media(RELEASE), Some(path(&bench, RELEASE, "média.wav")));
    assert!(path(&bench, RELEASE, "enregistrement.mp4").is_file());
    assert!(!path(&bench, RELEASE, "média.mp4").exists());
    assert!(bench.named_recording(RELEASE).old_files.iter().any(|f| f.suffix == "enregistrement.mp4" && !f.read));
}

// --- Stopped, refused, repeated -----------------------------------------------------------------------

#[test]
fn a_conversion_stopped_anywhere_reads_whole_and_is_finished_at_the_next_launch() {
    let expected = Bench::on_fixtures();
    for steps in 1..8 {
        let mut bench = Bench::on_old_fixtures();
        if steps & 1 != 0 {
            std::fs::rename(path(&bench, RELEASE, "enregistrement.mp4"), path(&bench, RELEASE, "média.mp4")).unwrap();
        }
        if steps & 2 != 0 {
            let sheet = path(&bench, RELEASE, "réunion.md");
            std::fs::write(&sheet, bench.read(&sheet).replace("\nsessions:", "\nsessions_claude:")).unwrap();
        }
        if steps & 4 != 0 {
            std::fs::rename(path(&bench, RELEASE, "réunion.md"), path(&bench, RELEASE, "fiche.md")).unwrap();
        }

        bench.greffier = Greffier::open(&bench.folder, adapters());
        assert_eq!(contents(&bench), recordings(&expected), "half converted ({steps:03b}), it reads whole");

        bench.reopen();
        assert_eq!(suffixes(&bench, RELEASE), CURRENT, "{steps:03b}");
        assert_eq!(recordings(&bench), recordings(&expected), "{steps:03b}");
        assert_eq!(bench.read(&path(&bench, RELEASE, "fiche.md")), bench.read(&path(&expected, RELEASE, "fiche.md")), "{steps:03b}");
    }
}

#[test]
fn a_folder_that_refuses_the_renames_keeps_its_recording_readable_until_it_accepts_them() {
    let expected = Bench::on_fixtures();
    let mut bench = Bench::on_old_fixtures();
    let folder = bench.folder.join(RELEASE);
    let before = snapshot(&folder);
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();

    bench.reopen();
    let read = contents(&bench);
    let rescanned = bench.greffier.rescan_folder();
    let after = snapshot(&folder);
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();

    assert_eq!(read, recordings(&expected));
    assert_eq!(rescanned, [], "trying again is not a change");
    assert_eq!(after, before);

    bench.greffier.rescan_folder();
    assert_eq!(suffixes(&bench, RELEASE), CURRENT, "converted as soon as the folder accepts it");
}

#[test]
fn a_file_that_cannot_be_renamed_goes_on_being_written_under_its_old_name() {
    let mut bench = Bench::on_old_fixtures();
    // Not a file: never replaced, and never read as the sheet.
    std::fs::create_dir(path(&bench, RELEASE, "fiche.md")).unwrap();
    bench.reopen();
    let id = bench.named_recording(RELEASE).id;
    assert_eq!(bench.recording(id).title, "Revue de release");

    bench.execute(Command::Pin { recording: id, pinned: true });

    let sheet = bench.read(&path(&bench, RELEASE, "réunion.md"));
    assert!(sheet.contains("\nepinglee: true\n"), "{sheet}");
    assert!(sheet.contains(&format!("(<{RELEASE} - média.mp4>)")), "the media was converted on its own: {sheet}");
}

// --- The sheet's content -----------------------------------------------------------------------------

#[test]
fn the_sheet_keeps_everything_it_says_unknown_keys_included() {
    let mut bench = Bench::on_old_fixtures();
    let sheet = path(&bench, RELEASE, "réunion.md");
    let edited = bench.read(&sheet).replace("statut:", "epinglee: true\nprojet: \"Aleno\" # ajouté à la main\nstatut:") + "\nUne note à moi.\n";
    std::fs::write(&sheet, &edited).unwrap();

    bench.reopen();

    let r = bench.named_recording(RELEASE);
    assert!(r.pinned);
    assert_eq!(r.title, "Revue de release");
    assert_eq!(r.markers.len(), 1);
    assert_eq!(r.speakers[0].name.as_deref(), Some("Alexandre"));
    assert_eq!((r.agent_sessions.review.as_deref(), r.agent_sessions.summary.as_deref()), (Some("sess-relecture"), Some("sess-bilan")));
    let expected = edited.replace("\nsessions:", "\nsessions_claude:").replace("[Enregistrement](", "[Média](").replace("- enregistrement.mp4", "- média.mp4");
    assert_eq!(bench.read(&path(&bench, RELEASE, "fiche.md")), expected, "only the key and the link to the media change");
}

#[test]
fn with_both_keys_the_current_one_wins_and_an_id_only_the_old_one_has_is_kept() {
    let mut bench = Bench::on_old_fixtures();
    let sheet = path(&bench, RELEASE, "réunion.md");
    std::fs::write(&sheet, bench.read(&sheet).replace("\nsessions:", "\nsessions_claude:\n  bilan: \"plus récente\"\nsessions:")).unwrap();

    bench.reopen();
    let ids = |bench: &Bench| {
        let s = bench.named_recording(RELEASE).agent_sessions.clone();
        (s.review.unwrap(), s.summary.unwrap())
    };
    let both = ("sess-relecture".to_string(), "plus récente".to_string());
    assert_eq!(ids(&bench), both);

    // Greffier's next write keeps a single key, with both ids.
    let id = bench.named_recording(RELEASE).id;
    bench.execute(Command::Pin { recording: id, pinned: true });
    let md = bench.read(&path(&bench, RELEASE, "fiche.md"));
    assert!(md.contains("\nsessions_claude:\n  relecture: \"sess-relecture\"\n  bilan: \"plus récente\"\n") && !md.contains("\nsessions:"), "{md}");
    bench.reopen();
    assert_eq!(ids(&bench), both);
}

#[test]
fn references_in_the_summary_follow_the_renamed_files_and_only_them() {
    let mut bench = Bench::on_old_fixtures();
    let summary = path(&bench, RELEASE, "bilan.md");
    let other = "[[2026-11-04 14h33 - Autre - réunion]]";
    let written = format!(
        "{}\n[[{RELEASE} - réunion]] [[{RELEASE} - réunion|la fiche]] [fiche](<{RELEASE} - réunion.md>) ![[{RELEASE} - enregistrement.mp4]] [[{RELEASE} - transcription]] {other} la réunion, {RELEASE} - réunion du lundi, l'enregistrement.mp4\r\n",
        bench.read(&summary)
    );
    std::fs::write(&summary, &written).unwrap();

    bench.reopen();

    let md = bench.read(&summary);
    let expected = written
        .replace(&format!("{RELEASE} - réunion]]"), &format!("{RELEASE} - fiche]]"))
        .replace(&format!("{RELEASE} - réunion|"), &format!("{RELEASE} - fiche|"))
        .replace(&format!("{RELEASE} - réunion.md"), &format!("{RELEASE} - fiche.md"))
        .replace(&format!("{RELEASE} - enregistrement.mp4"), &format!("{RELEASE} - média.mp4"));
    assert_eq!(md, expected);
    assert!(md.contains(other) && md.contains("réunion du lundi"));
    assert_eq!(bench.named_recording(RELEASE).summary, md);
    assert_eq!(bench.greffier.rescan_folder(), []);
}

// --- Files in use ---------------------------------------------------------------------------------------

#[test]
fn a_crashed_capture_is_converted_once_nothing_writes_its_media() {
    let mut bench = Bench::on_old_fixtures();
    let (sheet, media) = (path(&bench, RELEASE, "réunion.md"), path(&bench, RELEASE, "enregistrement.mp4"));
    std::fs::write(&sheet, bench.read(&sheet).replace("statut: terminee", "statut: enregistrement_en_cours")).unwrap();
    // Written seconds ago: another Greffier may still be capturing it.
    just_written(&media);
    bench.reopen();
    assert_eq!(suffixes(&bench, RELEASE), OLD, "the whole recording waits");
    assert_eq!(bench.named_recording(RELEASE).status, Status::CaptureInterrupted);
    assert_eq!(bench.greffier.rescan_folder(), []);
    assert_eq!(suffixes(&bench, RELEASE), OLD);

    long_ago(&media);
    bench.reopen();
    assert_eq!(suffixes(&bench, RELEASE), CURRENT);
    assert_eq!(bench.named_recording(RELEASE).status, Status::CaptureInterrupted, "still to be processed by the user");
}

#[test]
fn the_running_capture_is_left_alone() {
    let mut bench = Bench::new();
    bench.execute(Command::StartCapture);
    bench.advance(2.0);
    let name = bench.greffier.capture().unwrap().folder_name.clone();
    // Whatever is put next to it waits for the end of the capture.
    std::fs::write(path(&bench, &name, "enregistrement.wav"), b"").unwrap();
    assert_eq!(bench.greffier.rescan_folder(), []);
    assert_eq!(suffixes(&bench, &name), ["enregistrement.wav", "fiche.md", "média.mp4"], "a capture writes the current names");
}

#[test]
fn a_recording_is_converted_before_its_processing_not_during_it() {
    // Before: the stage gets the current names.
    let mut bench = Bench::on_old_fixtures();
    let id = bench.named_recording(RELEASE).id;
    bench.execute(Command::Redo { recording: id, stage: Stage::Transcription });
    bench.advance(0.2);
    assert!(matches!(bench.recording(id).status, Status::Running { .. }));
    assert_eq!(suffixes(&bench, RELEASE), CURRENT);

    // During: the player had it open when the stage started, under its old names. Once it closes,
    // only the stage holds it.
    let (mut bench, id, media) = old_names_held_by_the_player();
    bench.execute(Command::Redo { recording: id, stage: Stage::Transcription });
    bench.advance(0.2);
    for _ in 0..3 {
        bench.greffier.media_closed();
        assert_eq!(bench.greffier.rescan_folder(), []);
        assert!(matches!(bench.recording(id).status, Status::Running { stage: Stage::Transcription, .. }));
        assert_eq!(suffixes(&bench, RELEASE), OLD, "in use by the stage");
        assert_eq!(bench.greffier.media_to_play(id), Some(media.clone()), "played meanwhile, under its old name");
        bench.advance(0.1);
    }
    bench.greffier.media_closed();
    bench.advance_until(id, |s| matches!(s, Status::Running { stage: Stage::Review, .. }));
    assert_eq!(suffixes(&bench, RELEASE), CURRENT, "between two stages, before the next one gets the files");

    // To the end: the last stage done, the next rescan converts.
    let (mut bench, id, _) = old_names_held_by_the_player();
    bench.execute(Command::Redo { recording: id, stage: Stage::Summary });
    bench.advance(0.2);
    bench.greffier.media_closed();
    bench.advance_until(id, |s| *s == Status::Done);
    let name = bench.recording(id).folder_name.clone();
    assert_ne!(name, RELEASE);
    assert_eq!(suffixes(&bench, &name), OLD, "the summary's title renamed the folder, with the names it had");
    assert_eq!(bench.greffier.rescan_folder(), []);
    assert_eq!(suffixes(&bench, &name), CURRENT);
}

/// A recording that the player has open under its old names: its media was too recent when it was
/// opened, and no longer is.
fn old_names_held_by_the_player() -> (Bench, RecordingId, PathBuf) {
    let mut bench = Bench::on_old_fixtures();
    let id = bench.named_recording(RELEASE).id;
    let media = path(&bench, RELEASE, "enregistrement.mp4");
    just_written(&media);
    bench.greffier.rescan_folder();
    bench.greffier.media_to_play(id);
    long_ago(&media);
    bench.greffier.rescan_folder();
    (bench, id, media)
}

/// The recording with its media alone, its trim asked for and its end to place.
fn trim_to_place(bench: &mut Bench) -> RecordingId {
    let id = bench.named_recording(MEDIA_ONLY).id;
    bench.execute(Command::FindEnd(id));
    for _ in 0..100 {
        if bench.greffier.trim(id) == Some(TrimState::NotFound) {
            return id;
        }
        bench.advance(0.1);
    }
    panic!("still {:?}", bench.greffier.trim(id));
}

#[test]
fn a_recording_is_converted_before_its_trim_not_during_it_and_the_trim_writes_the_current_name() {
    // Before.
    let mut bench = Bench::on_old_fixtures();
    let id = trim_to_place(&mut bench);
    assert_eq!(suffixes(&bench, MEDIA_ONLY), ["fiche.md", "média.mp4"]);
    bench.execute(Command::Trim { recording: id, start: 0.0, end: 8.0 });
    bench.advance(1.5);
    assert_eq!(suffixes(&bench, MEDIA_ONLY), ["fiche.md", "média.mp4"]);
    assert_eq!(bench.recording(id).duration, 8.0);

    // During.
    let mut bench = Bench::on_old_fixtures();
    let trash = FakeTrash::new();
    let media = path(&bench, MEDIA_ONLY, "enregistrement.mp4");
    let original = std::fs::read(&media).unwrap();
    just_written(&media);
    bench.greffier = Greffier::open(&bench.folder, Adapters { trash: Box::new(trash.clone()), ..adapters() });
    let id = trim_to_place(&mut bench);
    long_ago(&media);
    bench.greffier.rescan_folder();
    assert_eq!(suffixes(&bench, MEDIA_ONLY), ["enregistrement.mp4", "fiche.md"], "the trim is pending");
    bench.execute(Command::Trim { recording: id, start: 0.0, end: 8.0 });
    bench.advance(0.5);
    bench.greffier.rescan_folder();
    assert!(media.is_file() && !path(&bench, MEDIA_ONLY, "média.mp4").exists(), "the trim reads it");
    let events = bench.advance(1.0);
    assert!(events.contains(&Event::Trimmed(id)), "{events:?}");
    assert_eq!(suffixes(&bench, MEDIA_ONLY), ["fiche.md", "média.mp4"], "converted as soon as it is trimmed");
    assert_eq!(bench.recording(id).duration, 8.0);
    assert_eq!(std::fs::read(trash.folder().join(media.file_name().unwrap())).unwrap(), original, "the original is in the trash");
    assert_eq!(bench.greffier.rescan_folder(), []);
}

#[test]
fn an_original_set_aside_by_an_old_trim_goes_back_before_the_conversion() {
    let mut bench = Bench::on_old_fixtures();
    let media = path(&bench, MEDIA_ONLY, "enregistrement.mp4");
    let original = std::fs::read(&media).unwrap();
    let staging = bench.folder.join(MEDIA_ONLY).join(greffier_core::trim::STAGING_FOLDER);
    std::fs::create_dir(&staging).unwrap();
    std::fs::rename(&media, staging.join(media.file_name().unwrap())).unwrap();
    std::fs::write(&media, b"trimmed copy").unwrap();
    long_ago(&media);

    // The folder appears as it is to a running Greffier: nothing is renamed before the recovery.
    bench.greffier.rescan_folder();
    assert_eq!(std::fs::read(&media).unwrap(), b"trimmed copy");

    bench.reopen();
    assert_eq!(suffixes(&bench, MEDIA_ONLY), ["média.mp4"]);
    assert_eq!(std::fs::read(path(&bench, MEDIA_ONLY, "média.mp4")).unwrap(), original);
}

#[test]
fn a_recording_is_converted_before_it_is_played_not_while_it_is() {
    let mut bench = Bench::on_old_fixtures();
    let id = bench.named_recording(RELEASE).id;
    assert_eq!(bench.greffier.media_to_play(id), Some(path(&bench, RELEASE, "média.mp4")), "the player gets the current name");
    assert_eq!(suffixes(&bench, RELEASE), CURRENT);

    let mut bench = Bench::on_old_fixtures();
    let (id, other) = (bench.named_recording(RELEASE).id, bench.named_recording(MEDIA_ONLY).id);
    let media = path(&bench, RELEASE, "enregistrement.mp4");
    just_written(&media);
    bench.greffier.rescan_folder();
    assert_eq!(bench.greffier.media_to_play(id), Some(media.clone()));
    long_ago(&media);
    bench.greffier.rescan_folder();
    assert_eq!(suffixes(&bench, RELEASE), OLD, "the player has it open");
    assert_eq!(suffixes(&bench, MEDIA_ONLY), ["média.mp4"], "the others do not wait");
    bench.greffier.media_to_play(other);
    assert_eq!(suffixes(&bench, RELEASE), CURRENT, "converted once the player lets go of it");
}

// --- Changes made outside the app ---------------------------------------------------------------------------

#[test]
fn greffier_own_renames_are_not_changes_made_outside_the_app() {
    let mut bench = Bench::on_old_fixtures();
    let summary = path(&bench, RELEASE, "bilan.md");
    std::fs::write(&summary, bench.read(&summary) + &format!("\n[[{RELEASE} - réunion]]\n")).unwrap();
    bench.greffier = Greffier::open(&bench.folder, adapters());

    assert_eq!(bench.greffier.rescan_folder(), [], "renamed and rewritten without a word");
    assert_eq!(suffixes(&bench, RELEASE), CURRENT);
    let r = bench.named_recording(RELEASE);
    assert_eq!(r.old_files, []);
    assert!(r.summary.contains(&format!("[[{RELEASE} - fiche]]")));
    assert_eq!(bench.greffier.rescan_folder(), []);
}

#[test]
fn a_sheet_edited_under_its_old_name_while_the_app_runs_is_picked_up_then_converted() {
    let mut bench = Bench::on_old_fixtures();
    let id = bench.named_recording(RELEASE).id;
    let sheet = path(&bench, RELEASE, "réunion.md");
    std::fs::write(&sheet, bench.read(&sheet).replace("SPEAKER_00: \"Alexandre\"", "SPEAKER_00: \"Alex\"")).unwrap();

    // Opened before the rescan: the edit is not read yet, so nothing is converted over it.
    bench.greffier.media_to_play(id);
    assert_eq!(suffixes(&bench, RELEASE), OLD);
    bench.greffier.media_closed();

    assert_eq!(bench.greffier.rescan_folder(), [Event::RecordingReread(id)]);
    assert_eq!(bench.recording(id).speakers[0].name.as_deref(), Some("Alex"));
    assert_eq!(suffixes(&bench, RELEASE), CURRENT);
    assert!(bench.read(&path(&bench, RELEASE, "fiche.md")).contains("SPEAKER_00: \"Alex\""));
    assert_eq!(bench.greffier.rescan_folder(), []);
}

#[test]
fn a_sheet_edited_under_its_old_name_while_it_is_played_is_picked_up_where_it_is() {
    let mut bench = Bench::on_old_fixtures();
    let id = bench.named_recording(RELEASE).id;
    let media = path(&bench, RELEASE, "enregistrement.mp4");
    just_written(&media);
    bench.greffier.rescan_folder();
    bench.greffier.media_to_play(id);
    long_ago(&media);
    let sheet = path(&bench, RELEASE, "réunion.md");
    std::fs::write(&sheet, bench.read(&sheet).replace("statut:", "epinglee: true\nstatut:")).unwrap();
    assert_eq!(bench.greffier.rescan_folder(), [Event::RecordingReread(id)]);
    assert!(bench.recording(id).pinned);
    assert_eq!(suffixes(&bench, RELEASE), OLD);
}

#[test]
fn a_file_added_under_an_old_name_while_the_app_runs_is_picked_up() {
    let mut bench = Bench::on_old_fixtures();
    let old_sheet = bench.read(&path(&bench, RELEASE, "réunion.md"));
    bench.reopen();

    // Next to the current one (a session that remembers the old path): left, and said.
    let id = bench.named_recording(RELEASE).id;
    std::fs::write(path(&bench, RELEASE, "réunion.md"), &old_sheet).unwrap();
    assert_eq!(bench.greffier.rescan_folder(), [Event::RecordingReread(id)]);
    assert_eq!(bench.recording(id).old_files, [OldFile { role: Role::Sheet, suffix: "réunion.md".into(), read: false }]);
    assert_eq!(bench.greffier.rescan_folder(), [], "once");
    assert_eq!(bench.read(&path(&bench, RELEASE, "réunion.md")), old_sheet);
    std::fs::remove_file(path(&bench, RELEASE, "réunion.md")).unwrap();
    assert_eq!(bench.greffier.rescan_folder(), [Event::RecordingReread(id)]);
    assert_eq!(bench.recording(id).old_files, []);

    // Where there was none: read, and converted.
    let id = bench.named_recording(MEDIA_ONLY).id;
    std::fs::write(path(&bench, MEDIA_ONLY, "réunion.md"), old_sheet.replace("Revue de release", "Ajoutée")).unwrap();
    assert_eq!(bench.greffier.rescan_folder(), [Event::RecordingReread(id)]);
    assert_eq!(bench.recording(id).title, "Ajoutée");
    assert_eq!(suffixes(&bench, MEDIA_ONLY), ["fiche.md", "média.mp4"]);
    assert_eq!(bench.greffier.rescan_folder(), []);
}

#[test]
fn an_old_recording_copied_into_the_folder_is_converted_once_the_copy_is_over() {
    let mut bench = Bench::on_old_fixtures();
    let elsewhere = bench.folder.with_extension("elsewhere");
    std::fs::rename(bench.folder.join(RELEASE), &elsewhere).unwrap();
    bench.reopen();
    assert_eq!(bench.greffier.recordings().len(), 2);

    // The Finder is copying the media.
    std::fs::rename(&elsewhere, bench.folder.join(RELEASE)).unwrap();
    let media = path(&bench, RELEASE, "enregistrement.mp4");
    just_written(&media);
    let events = bench.greffier.rescan_folder();
    let id = bench.named_recording(RELEASE).id;
    assert_eq!(events, [Event::RecordingAppeared(id)]);
    assert_eq!(suffixes(&bench, RELEASE), OLD, "a file being copied keeps its name");

    // Over, it gives the media its own date back.
    long_ago(&media);
    assert_eq!(bench.greffier.rescan_folder(), [Event::RecordingReread(id)]);
    assert_eq!(suffixes(&bench, RELEASE), CURRENT);
    assert_eq!(bench.greffier.rescan_folder(), []);
}

// --- Accents --------------------------------------------------------------------------------------------------

/// `é` as macOS tools may write it: `e` and a combining accent.
fn decomposed(name: &str) -> String {
    name.replace('é', "e\u{301}")
}

#[test]
fn decomposed_names_are_converted_like_the_others() {
    let mut bench = Bench::on_old_fixtures();
    let media = path(&bench, MEDIA_ONLY, "enregistrement.mp4");
    std::fs::rename(&media, media.with_file_name(decomposed(&format!("{MEDIA_ONLY} - enregistrement.mp4")))).unwrap();
    let sheet = path(&bench, RELEASE, "réunion.md");
    std::fs::rename(&sheet, sheet.with_file_name(decomposed(&format!("{RELEASE} - réunion.md")))).unwrap();
    assert!(suffixes(&bench, RELEASE).contains(&"re\u{301}union.md".to_string()), "decomposed on disk");

    bench.reopen();

    assert_eq!(suffixes(&bench, RELEASE), CURRENT);
    assert_eq!(suffixes(&bench, MEDIA_ONLY), ["média.mp4"]);
    assert_eq!(bench.named_recording(RELEASE).agent_sessions.review.as_deref(), Some("sess-relecture"));
}

#[test]
fn a_decomposed_current_name_is_not_replaced_and_follows_a_new_title() {
    let mut bench = Bench::on_old_fixtures();
    let current = bench.folder.join(MEDIA_ONLY).join(decomposed(&format!("{MEDIA_ONLY} - média.mp4")));
    std::fs::copy(path(&bench, RELEASE, "enregistrement.mp4"), &current).unwrap();
    std::fs::write(path(&bench, MEDIA_ONLY, "enregistrement.mp4"), b"the old one").unwrap();
    let read = std::fs::read(&current).unwrap();

    bench.reopen();

    assert_eq!(std::fs::read(&current).unwrap(), read);
    assert_eq!(std::fs::read(path(&bench, MEDIA_ONLY, "enregistrement.mp4")).unwrap(), b"the old one");

    let id = bench.named_recording(MEDIA_ONLY).id;
    bench.execute(Command::ChangeTitle { recording: id, title: "Démo".into() });
    let name = bench.recording(id).folder_name.clone();
    assert_eq!(suffixes(&bench, &name), ["enregistrement.mp4", "fiche.md", "média.mp4"]);
    assert_eq!(std::fs::read(path(&bench, &name, "média.mp4")).unwrap(), read);
}

// --- The search cache ------------------------------------------------------------------------------------------

#[test]
fn the_search_cache_finds_recordings_under_both_names_and_survives_the_conversion() {
    let mut bench = Bench::on_old_fixtures();
    let cache = bench.enable_search_cache();
    // Kept only if the entry is taken as it is: a rebuilt one would not say it.
    let entry = cache.join("2026-11-18 09h15 - Réunion.json");
    let json = bench.read(&entry);
    assert!(json.contains("mesures"), "{json}");
    std::fs::write(&entry, json.replace("mesures", "kangourous")).unwrap();

    let mut reader = Greffier::open(&bench.folder, adapters());
    reader.read_search_cache(&cache);
    assert_eq!((reader.search("kangourous").len(), reader.search("prévient").len()), (1, 1), "before");

    bench.reopen();
    bench.enable_search_cache();
    assert_eq!((bench.greffier.search("kangourous").len(), bench.greffier.search("prévient").len()), (1, 1), "after: a rename alone changes no fingerprint");
}
