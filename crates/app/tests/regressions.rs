//! Regressions of the cycle 1 QA and since: each test replays a UI bug as the user met it, and
//! fails with the fix taken out. The commit (and issue) of the fix is named on each test. A few
//! reference tests, which say so, pin the behaviour without the bug's condition that a
//! regression test must match: they pass without the fix.

mod support;

use greffier::{App, Page, Tab};
use greffier_core::adapters::{Permission, PermissionState, Permissions};
use greffier_core::fake::FakeCapture;
use greffier_core::{Command, Greffier, RecordingId, Stage, Status, demo};
use rune::{Key, MediaSource, PlayerState, Runtime, Shortcut};
use rune_kit::ShortcutRecorderState;
use support::*;

// --- The macOS permissions card ---------------------------------------------------------------

/// The prototype's recordings, macOS's permissions standing in `permissions` (the sources) and
/// `notifications`.
fn app_with_permissions(permissions: &MacPermissions, notifications: &FakeNotifications) -> Runtime<App> {
    let core = Greffier::with_recordings(temp_folder(), adapters_with(|a| a.capture = permissions.capture()), demo::recordings());
    let mut rt = app_on(core);
    // The notification permission is macOS's in the live app only: the test stands for macOS.
    let notifications = notifications.clone();
    rt.update(move |s, _| s.notifications = Some(Box::new(notifications)));
    settle(&mut rt);
    rt
}

/// `3b5243d` (#26): after « Autoriser » in the macOS prompt, the card kept showing the permission
/// as missing until something else redrew the page.
#[test]
fn the_capture_page_shows_the_screen_permission_granted_in_the_macos_prompt_without_a_click() {
    let permissions = MacPermissions::new(Permissions { screen: PermissionState::ToRequest, ..Permissions::GRANTED });
    let mut rt = app_with_permissions(&permissions, &FakeNotifications::new(PermissionState::Granted));
    // The capture cannot start without the screen: its page shows the card.
    tap(&mut rt, "record");
    assert!(state(&mut rt, |s| s.page == Page::Capture && !s.recorded()));

    tap(&mut rt, "perm-screen-allow");
    assert_eq!(permissions.asked(), [Permission::Screen], "the button shows the macOS prompt");
    wait(&mut rt, 1.0);
    assert!(shown(&rt, "perm-screen-allow"), "unanswered, the permission is still to grant");

    // « Autoriser » in the macOS prompt.
    permissions.set(Permission::Screen, PermissionState::Granted);
    wait(&mut rt, 1.0);

    assert!(shown(&rt, "perm-screen"));
    assert!(!shown(&rt, "perm-screen-allow"), "the card shows the screen permission granted");
}

/// `3b5243d` (#26) and `45eee6b`: the settings card follows System Settings, for the sources and
/// for the notifications « Bilan prêt » needs.
#[test]
fn the_settings_card_follows_permissions_granted_in_system_settings_notifications_included() {
    let permissions = MacPermissions::new(Permissions { micro: PermissionState::Denied, ..Permissions::GRANTED });
    let notifications = FakeNotifications::new(PermissionState::Denied);
    let mut rt = app_with_permissions(&permissions, &notifications);
    tap(&mut rt, "nav-settings");
    wait_for_motion(&mut rt);
    assert!(shown(&rt, "perm-micro-settings"));
    assert!(shown(&rt, "perm-notifications-settings"));

    permissions.set(Permission::Micro, PermissionState::Granted);
    wait(&mut rt, 1.0);
    assert!(!shown(&rt, "perm-micro-settings"), "the micro shows granted");
    assert!(shown(&rt, "perm-notifications-settings"));

    notifications.set(PermissionState::Granted);
    wait(&mut rt, 1.0);
    assert!(shown(&rt, "perm-notifications"));
    assert!(!shown(&rt, "perm-notifications-settings"), "the notifications show granted");
}

/// `45eee6b`: « Bilan prêt » was dropped silently when macOS refused notifications; the card now
/// has their line, and its button asks macOS.
#[test]
fn allow_on_the_notifications_line_asks_macos_and_the_line_shows_the_answer() {
    let notifications = FakeNotifications::new(PermissionState::ToRequest);
    let mut rt = app_with_permissions(&MacPermissions::new(Permissions::GRANTED), &notifications);
    tap(&mut rt, "nav-settings");
    wait_for_motion(&mut rt);

    tap(&mut rt, "perm-notifications-allow");
    assert_eq!(notifications.asked(), 1, "the button shows the macOS prompt");
    notifications.set(PermissionState::Granted);
    wait(&mut rt, 1.0);

    assert!(shown(&rt, "perm-notifications"));
    assert!(!shown(&rt, "perm-notifications-allow"));
}

// --- The capture shortcut ---------------------------------------------------------------------

/// `9e2faa5`: the global shortcut is released while the settings field captures a new one. A
/// capture started from the menu bar opened its page while the field captured: the field never lost
/// its focus, kept capturing, and the shortcut stayed released.
#[test]
fn a_capture_started_from_the_menu_bar_during_a_shortcut_entry_ends_it_and_gives_the_shortcut_back() {
    let system = FakeShortcuts::default();
    let chord: Shortcut = "cmd+shift+r".parse().expect("shortcut");
    let mut rt = app_on(demo_core());
    // Launched with ⇧⌘R remembered: the app registers it (in the window, with its handle).
    let (registrar, remembered) = (system.clone(), chord.clone());
    rt.update(move |s, _| {
        s.shortcuts = Some(Box::new(registrar));
        s.shortcut = ShortcutRecorderState::new(Some(remembered));
        s.register_record_shortcut();
    });
    assert_eq!(system.active(), [chord.clone()]);

    tap(&mut rt, "nav-settings");
    wait_for_motion(&mut rt);
    tap(&mut rt, "record-shortcut");
    assert!(state(&mut rt, |s| s.shortcut.is_recording()), "the field captures");
    // In the window, the app handle runs this right after the field's press; the tests have none.
    rt.update(|s, _| s.follow_shortcut_capture());
    assert!(system.active().is_empty(), "⇧⌘R is released while the field captures");

    // « Démarrer » in the menu bar: its choice runs this on the UI thread.
    rt.update(|s, _| {
        if !s.recorded() {
            s.toggle_capture()
        }
    });
    settle(&mut rt);

    state(&mut rt, |s| {
        assert!(s.page == Page::Capture && s.recorded());
        assert!(!s.shortcut.is_recording(), "the capture ended with its field");
    });
    assert_eq!(system.active(), [chord], "⇧⌘R starts and stops the capture again");
}

// --- Typed letters and text fields ------------------------------------------------------------

/// The first processed recording with speakers, open from the sidebar.
fn open_a_done_recording(rt: &mut Runtime<App>) -> RecordingId {
    let id = state(rt, |s| s.core.recordings().iter().find(|m| m.status == Status::Done && m.active_speakers().count() > 1).expect("a processed recording").id);
    tap(rt, &format!("m{id}"));
    wait(rt, 0.5);
    id
}

/// `be2594a`: once a click elsewhere took the focus of the speaker's
/// name field, the next letters reached the page: an f opened the video in full screen.
#[test]
fn after_a_click_away_from_the_speaker_name_field_f_and_space_stay_out_of_the_page() {
    let mut rt = app_on(demo_core());
    open_a_done_recording(&mut rt);
    press(&mut rt, cmd('4'));
    scroll_page_to(&mut rt, "spk1-rename");
    tap(&mut rt, "spk1-rename");
    assert!(rt.has_focus(), "the name field has the keyboard");

    // A click in another speaker's card, off its buttons (in its padding).
    let [x, y, _, _] = rect(&rt, "spk0");
    click_at(&mut rt, x + 6.0, y + 6.0);
    assert!(!rt.has_focus(), "the click took the field's focus");
    assert!(shown(&rt, "spk1-name"), "the field is still open");

    press(&mut rt, key('f'));
    press(&mut rt, key(' '));

    state(&mut rt, |s| {
        assert!(!s.fullscreen, "f is typing, not full screen");
        assert!(!s.playing, "space is typing, not playback");
    });
}

/// `be2594a`: the title window did not hold the page's ⌘ shortcuts back: ⌘1 to ⌘5 changed the
/// tab behind it, ⌘⌫ asked to delete the recording.
#[test]
fn the_page_behind_the_title_window_takes_no_command_shortcut() {
    let mut rt = app_on(demo_core());
    open_a_done_recording(&mut rt);
    tap(&mut rt, "recording-title");
    wait_for_motion(&mut rt);
    assert!(state(&mut rt, |s| s.rename.is_some()));

    press(&mut rt, cmd('2'));
    press(&mut rt, rune::KeyEvent { key: Key::Backspace, mods: rune::Mods { cmd: true, ..rune::Mods::default() } });

    state(&mut rt, |s| {
        assert!(s.rename.is_some(), "the title window stays open");
        assert!(s.tab == Tab::Summary, "⌘2 waits for the window to close");
        assert!(s.confirm_delete.is_none(), "⌘⌫ waits for the window to close");
    });
}

// --- Short recordings -------------------------------------------------------------------------

/// The prototype's recordings, with a capture in real time ×4 (a few seconds make a short recording).
fn app_capturing_fast() -> Runtime<App> {
    app_on(Greffier::with_recordings(temp_folder(), adapters_with(|a| a.capture = Box::new(FakeCapture::new(4.0, 0.0))), demo::recordings()))
}

fn recording_ids(rt: &mut Runtime<App>) -> Vec<RecordingId> {
    state(rt, |s| s.core.recordings().iter().map(|m| m.id).collect())
}

/// The recording that appeared since `before`.
fn new_recording(rt: &mut Runtime<App>, before: &[RecordingId]) -> RecordingId {
    let after = recording_ids(rt);
    let new: Vec<RecordingId> = after.into_iter().filter(|id| !before.contains(id)).collect();
    assert_eq!(new.len(), 1, "one new recording");
    new[0]
}

/// Records about 8 s from the sidebar's button and the capture page's stop button.
fn record_short_from_the_window(rt: &mut Runtime<App>) -> RecordingId {
    let before = recording_ids(rt);
    tap(rt, "record");
    wait(rt, 2.0);
    tap(rt, "stop");
    new_recording(rt, &before)
}

fn status(rt: &mut Runtime<App>, id: RecordingId) -> Option<Status> {
    state(rt, |s| s.core.recording(id).map(|m| m.status.clone()))
}

/// `1703d2c` (#23): a second short recording stopped while the question about the first was open
/// replaced it: the first was never asked about nor processed.
#[test]
fn two_short_recordings_in_a_row_are_asked_about_one_after_the_other() {
    let mut rt = app_capturing_fast();
    let first = record_short_from_the_window(&mut rt);
    assert!(shown(&rt, "short-keep"), "the app asks about the first");
    // The second, started and stopped from the menu bar while the question is open.
    let before = recording_ids(&mut rt);
    rt.update(|s, _| s.toggle_capture());
    wait(&mut rt, 1.5);
    rt.update(|s, _| s.toggle_capture());
    settle(&mut rt);
    let second = new_recording(&mut rt, &before);

    tap(&mut rt, "short-keep");
    assert!(status(&mut rt, first).as_ref().and_then(queued_at).is_some(), "« Garder » answered the first: it is processed");
    assert_eq!(status(&mut rt, second), Some(Status::ToProcess), "the second waits for its own answer");
    assert!(shown(&rt, "short-delete"), "the app now asks about the second");

    tap(&mut rt, "short-delete");
    assert_eq!(status(&mut rt, second), None, "« Supprimer » answered the second");
    assert!(status(&mut rt, first).is_some());
    assert!(!shown(&rt, "short-keep"), "nothing left to ask");
}

/// `32929a9`: a click outside the short recording question (the one bringing the window to the
/// front) closed it unanswered; Escape now keeps the recording, like « Garder ».
#[test]
fn a_click_outside_the_short_recording_question_leaves_it_open_and_escape_keeps_the_recording() {
    let mut rt = app_capturing_fast();
    let id = record_short_from_the_window(&mut rt);

    let (x, y) = on_screen(&rt, "nav-home");
    click_at(&mut rt, x, y);
    assert!(shown(&rt, "short-keep"), "the question is still asked");
    assert_eq!(status(&mut rt, id), Some(Status::ToProcess), "nothing answered it");

    press(&mut rt, named(Key::Escape));

    assert!(!shown(&rt, "short-keep"));
    assert!(status(&mut rt, id).as_ref().and_then(queued_at).is_some(), "Escape kept the recording: it is processed");
}

// --- Interrupted captures ---------------------------------------------------------------------

/// `4f28b17`: the page of a recording whose capture was interrupted showed a processing panel that
/// could be neither started nor stopped; it now offers processing, like a recording to process.
#[test]
fn an_interrupted_capture_can_be_processed_from_its_page() {
    let capture = FakeCapture::new(30.0, 0.0).broken_at(90.0, "the display disappeared");
    let mut rt = app_on(Greffier::with_recordings(temp_folder(), adapters_with(|a| a.capture = Box::new(capture)), demo::recordings()));
    let before = recording_ids(&mut rt);
    tap(&mut rt, "record");
    wait(&mut rt, 4.0);
    let id = new_recording(&mut rt, &before);
    assert!(state(&mut rt, |s| s.page == Page::Recording(id) && !s.recorded()), "the app shows what was captured");
    assert_eq!(status(&mut rt, id), Some(Status::CaptureInterrupted));

    tap(&mut rt, "process");

    assert!(status(&mut rt, id).as_ref().and_then(queued_at).is_some(), "the recording of the interrupted capture is processed");
}

// --- The player after a rename ----------------------------------------------------------------

/// The core tests' sample recordings, on disk, with the recording to process (media and
/// transcription, no summary) open from the sidebar, and its player at 5 s, paused.
fn recording_with_its_media_open_at_five_seconds() -> (Runtime<App>, RecordingId) {
    let mut rt = app_on(Greffier::open(fixtures_folder(), demo::adapters()));
    let id = state(&mut rt, |s| {
        s.core.recordings().iter().find(|m| m.summary.is_empty() && !m.utterances.is_empty() && s.core.media_file(m.id).is_some()).expect("a recording to process with a media").id
    });
    tap(&mut rt, &format!("m{id}"));
    wait_for_motion(&mut rt);
    rt.update(|s, _| s.seek(5.0));
    settle(&mut rt);
    (rt, id)
}

/// The open recording's player plays its media as it is now on disk.
fn assert_player_on_the_media(rt: &mut Runtime<App>, id: RecordingId) {
    state(rt, |s| {
        let file = s.core.media_file(id).expect("the media, renamed with its folder");
        let player = s.player().expect("the open recording has its player");
        assert_eq!(player.source(), &MediaSource::File(file), "the player follows the renamed media");
        assert!(!matches!(player.state(), PlayerState::Failed(_)), "the player can read the media: {:?}", player.state());
    });
}

/// #42: a title changed by hand while the recording's page was open left its player on the
/// media's old path: the next « Lire » failed with « Impossible de lire l'enregistrement de
/// cette réunion. » until the page was left.
#[test]
fn a_recording_renamed_by_hand_while_its_page_is_open_plays_its_renamed_media_from_where_it_was() {
    let (mut rt, id) = recording_with_its_media_open_at_five_seconds();
    let before = state(&mut rt, |s| s.core.media_file(id).expect("the media"));

    rt.update(move |s, _| s.command(Command::ChangeTitle { recording: id, title: "Environnement démo".into() }));
    settle(&mut rt);

    assert_ne!(state(&mut rt, |s| s.core.media_file(id)), Some(before), "the media moved with the title");
    assert_player_on_the_media(&mut rt, id);
    state(&mut rt, |s| {
        let player = s.player().expect("the player");
        assert!((player.time() - 5.0).abs() < 0.05, "the position is kept: {}", player.time());
        assert!((s.pos - 5.0).abs() < 0.05, "the page's position is kept: {}", s.pos);
        assert!(!player.is_playing() && !s.playing, "paused, it stays paused");
    });
}

/// #42: renamed by hand during playback, the recording goes on playing its renamed media.
#[test]
fn a_recording_renamed_by_hand_during_playback_goes_on_playing() {
    let (mut rt, id) = recording_with_its_media_open_at_five_seconds();
    press(&mut rt, key(' '));
    assert!(state(&mut rt, |s| s.playing), "space plays");

    rt.update(move |s, _| s.command(Command::ChangeTitle { recording: id, title: "Environnement démo".into() }));
    settle(&mut rt);

    assert_player_on_the_media(&mut rt, id);
    state(&mut rt, |s| {
        let player = s.player().expect("the player");
        assert!(player.is_playing() && s.playing, "playback goes on");
        assert!(player.time() >= 5.0 - 0.05, "from where it was, not from the start: {}", player.time());
    });
}

/// #42, as it was met: the summary that lands while the recording's page is open gives its title
/// to the recording, which renames the folder and the media; the player follows.
#[test]
fn a_recording_renamed_by_its_summary_while_its_page_is_open_plays_its_renamed_media_from_where_it_was() {
    let (mut rt, id) = recording_with_its_media_open_at_five_seconds();
    let before = state(&mut rt, |s| s.core.media_file(id).expect("the media"));
    tap(&mut rt, "process");
    let all_stages: f64 = Stage::ALL.into_iter().map(demo::simulated_duration).sum();
    wait(&mut rt, all_stages + 1.0);
    assert_eq!(status(&mut rt, id), Some(Status::Done), "the summary is ready");
    assert_ne!(state(&mut rt, |s| s.core.media_file(id)), Some(before), "the summary's title renamed the media");

    assert_player_on_the_media(&mut rt, id);
    state(&mut rt, |s| {
        let player = s.player().expect("the player");
        assert!((player.time() - 5.0).abs() < 0.05, "the position is kept: {}", player.time());
        assert!(!player.is_playing() && !s.playing, "paused, it stays paused");
    });
}

/// Plays the open recording's media to its end: the player has ended there.
fn play_to_the_end(rt: &mut Runtime<App>) {
    let duration = state(rt, |s| s.player().and_then(|p| p.duration()).expect("the media's duration"));
    rt.update(move |s, _| s.seek(duration - 0.5));
    press(rt, key(' '));
    wait(rt, 1.5);
    state(rt, |s| {
        let player = s.player().expect("the player");
        assert_eq!(player.state(), PlayerState::Ended, "played to the end");
        assert!(!s.playing, "the page shows playback stopped");
    });
}

/// After the end of the media, the first « Lire » plays it again from the beginning.
fn assert_the_first_press_plays_again(rt: &mut Runtime<App>) {
    press(rt, key(' '));
    wait(rt, 0.5);
    state(rt, |s| {
        let player = s.player().expect("the player");
        assert!(player.is_playing() && s.playing, "the first press plays: {:?}", player.state());
        assert!(player.time() < 1.0, "from the beginning: {}", player.time());
    });
}

/// Reference for #42 (passes without the fix): without a rename, the first « Lire » after the
/// end plays the media again, what a renamed recording must do too.
#[test]
fn the_first_press_after_the_end_of_the_media_plays_it_again() {
    let (mut rt, _) = recording_with_its_media_open_at_five_seconds();
    play_to_the_end(&mut rt);

    assert_the_first_press_plays_again(&mut rt);
}

/// #42 (round 2): renamed once its media had played to the end, the recording's new player
/// was put at the end but not ended, so the first « Lire » ended it again and played nothing.
#[test]
fn a_recording_renamed_after_its_media_played_to_the_end_plays_again_at_the_first_press() {
    let (mut rt, id) = recording_with_its_media_open_at_five_seconds();
    play_to_the_end(&mut rt);

    rt.update(move |s, _| s.command(Command::ChangeTitle { recording: id, title: "Environnement démo".into() }));
    settle(&mut rt);
    assert_player_on_the_media(&mut rt, id);

    assert_the_first_press_plays_again(&mut rt);
}
