//! A pinned recording (sheet: `epinglee: true`): the only sidebar state the recordings folder keeps.
//! The pin round-trips through the sheet, and a pin added or removed outside the app is taken
//! into account at the next rescan, as any sheet change.

mod bench;

use bench::Bench;
use greffier_core::{Command, Event, Role};

const RELEASE: &str = "2026-11-20 10h00 - Revue de release";

#[test]
fn a_recording_is_not_pinned_until_the_user_pins_it() {
    let bench = Bench::on_fixtures();
    assert!(bench.greffier.recordings().iter().all(|m| !m.pinned));
    let sheet = bench.read(&bench.greffier.folder().file(RELEASE, Role::Sheet));
    assert!(!sheet.contains("epinglee"), "absent: not pinned");
}

#[test]
fn pinning_writes_epinglee_into_the_sheet_and_unpinning_removes_it() {
    let mut bench = Bench::on_fixtures();
    let id = bench.named_recording(RELEASE).id;
    let path = bench.greffier.folder().file(RELEASE, Role::Sheet);

    bench.execute(Command::Pin { recording: id, pinned: true });
    assert!(bench.recording(id).pinned);
    assert!(bench.read(&path).contains("\nepinglee: true\n"), "{}", bench.read(&path));
    bench.reopen();
    let id = bench.named_recording(RELEASE).id;
    assert!(bench.recording(id).pinned, "still pinned at next launch");

    bench.execute(Command::Pin { recording: id, pinned: false });
    assert!(!bench.recording(id).pinned);
    assert!(!bench.read(&path).contains("epinglee"));
    bench.reopen();
    assert!(!bench.named_recording(RELEASE).pinned);
}

#[test]
fn greffier_own_pin_is_not_a_change_made_outside_the_app() {
    let mut bench = Bench::on_fixtures();
    let id = bench.named_recording(RELEASE).id;
    bench.execute(Command::Pin { recording: id, pinned: true });
    assert_eq!(bench.greffier.rescan_folder(), []);
}

#[test]
fn a_pin_added_or_removed_outside_the_app_is_taken_into_account() {
    let mut bench = Bench::on_fixtures();
    let id = bench.named_recording(RELEASE).id;
    let path = bench.greffier.folder().file(RELEASE, Role::Sheet);
    let sheet = bench.read(&path);
    std::fs::write(&path, sheet.replacen("statut:", "epinglee: true\nstatut:", 1)).unwrap();

    assert_eq!(bench.greffier.rescan_folder(), [Event::RecordingReread(id)]);
    assert!(bench.recording(id).pinned);

    std::fs::write(&path, sheet).unwrap();
    assert_eq!(bench.greffier.rescan_folder(), [Event::RecordingReread(id)]);
    assert!(!bench.recording(id).pinned);
}

#[test]
fn pinning_an_unknown_recording_is_refused() {
    let mut bench = Bench::on_fixtures();
    assert!(bench.greffier.execute(Command::Pin { recording: 999, pinned: true }).is_err());
}
