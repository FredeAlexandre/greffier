//! A recordings folder from before ADR 0008 (`… - réunion.md`, `… - enregistrement.mp4`) opened in
//! the app: converted at launch, never while the player has the media open, and what is left unread
//! said on the « Infos » tab.

mod support;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use greffier::{App, Page, Tab};
use greffier_core::{Greffier, RecordingId, demo};
use rune::{MediaSource, PlayerState, Runtime};
use support::*;

const RELEASE: &str = "2026-11-20 10h00 - Revue de release";

/// The sample recordings under their old names, their media an hour old.
fn old_folder() -> PathBuf {
    let root = fixtures_folder();
    for folder in std::fs::read_dir(&root).unwrap().flatten().filter(|f| f.path().is_dir()) {
        for file in std::fs::read_dir(folder.path()).unwrap().flatten() {
            let name = file.file_name().into_string().unwrap();
            let old = file.path().with_file_name(name.replace(" - fiche.md", " - réunion.md").replace(" - média.mp4", " - enregistrement.mp4"));
            std::fs::rename(file.path(), &old).unwrap();
            modified(&old, Duration::from_secs(3600));
        }
    }
    root
}

fn modified(file: &Path, ago: Duration) {
    std::fs::File::options().append(true).open(file).unwrap().set_modified(SystemTime::now() - ago).unwrap();
}

fn file(root: &Path, suffix: &str) -> PathBuf {
    root.join(RELEASE).join(format!("{RELEASE} - {suffix}"))
}

fn release(rt: &mut Runtime<App>) -> RecordingId {
    state(rt, |s| s.core.recordings().iter().find(|r| r.folder_name == RELEASE).expect("the recording").id)
}

/// The open recording's player plays this file.
fn assert_plays(rt: &mut Runtime<App>, media: &Path) {
    state(rt, |s| {
        let player = s.player().expect("the open recording has its player");
        assert_eq!(player.source(), &MediaSource::File(media.to_path_buf()));
        assert!(!matches!(player.state(), PlayerState::Failed(_)), "{:?}", player.state());
    });
}

#[test]
fn a_folder_with_old_names_opens_converted_and_plays() {
    let root = old_folder();
    let mut rt = app_on(Greffier::launch(&root, demo::adapters()));
    let id = release(&mut rt);
    assert!(file(&root, "fiche.md").is_file() && !file(&root, "réunion.md").exists());

    tap(&mut rt, &format!("m{id}"));

    state(&mut rt, |s| assert_eq!(s.recording().map(|r| r.title.as_str()), Some("Revue de release")));
    assert_plays(&mut rt, &file(&root, "média.mp4"));
}

#[test]
fn a_media_open_in_the_player_keeps_its_name_until_its_page_is_left() {
    let root = old_folder();
    let old = file(&root, "enregistrement.mp4");
    // Too recent to be converted at launch.
    modified(&old, Duration::ZERO);
    let mut rt = app_on(Greffier::launch(&root, demo::adapters()));
    let id = release(&mut rt);
    tap(&mut rt, &format!("m{id}"));
    assert_plays(&mut rt, &old);
    modified(&old, Duration::from_secs(3600));

    rt.update(|s, _| _ = s.core.rescan_folder());
    settle(&mut rt);
    assert!(old.is_file(), "the player has it open");
    assert_plays(&mut rt, &old);

    rt.update(|s, _| s.page = Page::Overview);
    settle(&mut rt);
    assert!(!old.exists() && file(&root, "média.mp4").is_file(), "converted once the page is left");
}

#[test]
fn the_infos_tab_names_the_file_left_unread() {
    let root = old_folder();
    std::fs::write(file(&root, "média.mp4"), std::fs::read(file(&root, "enregistrement.mp4")).unwrap()).unwrap();
    let mut rt = app_on(Greffier::launch(&root, demo::adapters()));
    let id = release(&mut rt);
    tap(&mut rt, &format!("m{id}"));
    rt.update(|s, _| s.tab = Tab::Info);
    settle(&mut rt);
    assert!(shown(&rt, "unread0"), "« Pas lu (ancien nom) : … - enregistrement.mp4 »");
    assert!(!shown(&rt, "unread1"), "the sheet was converted");
}
