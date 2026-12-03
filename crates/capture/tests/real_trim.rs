//! Smoke test of the trim on this Mac, run on purpose with `cargo xtask smoke` (`#[ignore]`d by
//! `cargo test`): ffmpeg writes a recording shaped like Greffier's (H.264 video, three AAC
//! tracks: mix, microphone, Mac audio) whose call ends after 2 minutes, followed by 8 minutes of
//! digital silence on the Mac audio with a 1 s notification in it. The core imports it with the
//! real adapters (Mac-audio levels by AVFoundation, passthrough export), proposes the end, trims,
//! and ffprobe reads the result back: same tracks and codecs, the proposed duration, the creation
//! date kept. It needs ffmpeg and ffprobe (`brew install ffmpeg`), and is skipped without them.
#![cfg(target_os = "macos")]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use greffier_capture::{MacMp4Muxer, MacTrimmer};
use greffier_core::adapters::Adapters;
use greffier_core::demo;
use greffier_core::fake::FakeTrash;
use greffier_core::folder::Import;
use greffier_core::trim::TrimState;
use greffier_core::{Command as CoreCommand, DateTime, Event, Greffier, MeetingId};
use greffier_engines::MacAudioLevels;
use serde_json::Value;

/// When the call ends in the synthetic recording, and how long the recording lasts, in seconds.
const CALL_END: f64 = 120.0;
const LENGTH: f64 = 600.0;
/// The notification in the silence after the call.
const BLIP_AT: f64 = 400.0;
const CREATION_TIME: &str = "2026-11-24T12:48:00.000000Z";

#[test]
#[ignore = "real Mac: AVFoundation reads and cuts a 10-minute medium written by ffmpeg (cargo xtask smoke)"]
fn a_recording_left_running_is_trimmed_at_the_end_of_the_call_without_re_encoding() {
    let (Some(ffmpeg), Some(ffprobe)) = (program("ffmpeg"), program("ffprobe")) else { return skip("ffmpeg / ffprobe not found (brew install ffmpeg)") };
    let temp = TempDir::new("trim");
    let media = temp.0.join("réunion oubliée.mp4");
    write_recording(&ffmpeg, &media, 0.0);
    let before = probe(&ffprobe, &media);

    let folder = temp.0.join("Réunions");
    std::fs::create_dir_all(&folder).expect("meetings folder");
    let trash = FakeTrash::new();
    let adapters = Adapters {
        audio_levels: Box::new(MacAudioLevels),
        trimmer: Box::new(MacTrimmer),
        mp4_muxing: Box::new(MacMp4Muxer),
        trash: Box::new(trash.clone()),
        ..demo::adapters()
    };
    let mut core = Greffier::open(&folder, adapters);
    let import = Import { recording: media.clone(), transcription: None, summary: None, start: DateTime::new(2026, 11, 24, 13, 48), title: "Réunion oubliée".into(), find_end: true };
    let id = core
        .execute(CoreCommand::Import(import))
        .expect("import")
        .into_iter()
        .find_map(|e| if let Event::MeetingImported(id) = e { Some(id) } else { None })
        .expect("imported meeting");
    let copy = core.recording_file(id).expect("the meeting's recording");
    let copy_created = std::fs::metadata(&copy).and_then(|m| m.created()).expect("creation date");

    // The analysis.
    let started = Instant::now();
    assert_eq!(core.trim(id), Some(TrimState::Analyzing));
    let end = wait_for(&mut core, id, |e| if let Event::TrimProposed { end, .. } = e { Some(*end) } else { None });
    eprintln!("proposed end: {end:.2} s (call ends at {CALL_END} s, notification at {BLIP_AT} s), found in {:.1} s", started.elapsed().as_secs_f64());
    assert!((CALL_END..CALL_END + 10.0).contains(&end), "proposed end {end} s, the call ends at {CALL_END} s");

    // The trim.
    let started = Instant::now();
    core.execute(CoreCommand::Trim { meeting: id, start: 0.0, end }).expect("trim");
    let message = wait_for(&mut core, id, |e| match e {
        Event::Trimmed(_) => Some(None),
        Event::TrimFailed { message, .. } => Some(Some(message.clone())),
        _ => None,
    });
    assert_eq!(message, None, "the trim failed");
    eprintln!("trimmed in {:.1} s", started.elapsed().as_secs_f64());

    let after = probe(&ffprobe, &copy);
    let streams = |p: &Value| -> Vec<String> {
        p["streams"].as_array().expect("streams").iter().map(|s| format!("{} {} {}", s["codec_type"].as_str().unwrap_or("?"), s["codec_name"].as_str().unwrap_or("?"), s["sample_rate"].as_str().map_or_else(|| format!("{}x{}", s["width"], s["height"]), |r| format!("{r} Hz {}ch", s["channels"])))).collect()
    };
    eprintln!("before: {:?}, {} s", streams(&before), before["format"]["duration"]);
    eprintln!("after:  {:?}, {} s", streams(&after), after["format"]["duration"]);
    assert_eq!(streams(&after), streams(&before), "every track kept, same codecs: nothing re-encoded");
    let duration = number(&after["format"]["duration"]);
    assert!((duration - end).abs() <= 2.5, "the trimmed recording lasts {duration} s, the proposed end is {end} s");
    let meeting_duration = core.meeting(id).expect("meeting").duration;
    assert!((meeting_duration - duration).abs() <= 0.05, "the meeting says {meeting_duration} s, the file {duration} s");

    // The creation date: in the MP4, and the file's.
    eprintln!("creation_time: {} -> {}", before["format"]["tags"]["creation_time"], after["format"]["tags"]["creation_time"]);
    assert_eq!(after["format"]["tags"]["creation_time"], CREATION_TIME);
    for s in after["streams"].as_array().expect("streams") {
        assert_eq!(s["tags"]["creation_time"], CREATION_TIME, "{s:#?}");
    }
    let created = std::fs::metadata(&copy).and_then(|m| m.created()).expect("creation date");
    let gap = created.duration_since(copy_created).unwrap_or_else(|e| e.duration());
    assert!(gap < Duration::from_secs(1), "the file's creation date moved by {gap:?}");

    // The untrimmed original went to the Trash, whole and under its own name; the user's medium
    // did not move.
    let trashed: Vec<_> = trash.trashed().iter().map(|p| p.file_name().map(|n| n.to_owned())).collect();
    assert_eq!(trashed, [copy.file_name().map(|n| n.to_owned())]);
    let trashed = probe(&ffprobe, &trash.folder().join(copy.file_name().expect("name")));
    assert!((number(&trashed["format"]["duration"]) - LENGTH).abs() < 1.0);
    assert!(media.is_file());
    // No temporary copy or staging folder left beside the recording.
    let stray: Vec<_> = std::fs::read_dir(copy.parent().expect("folder")).expect("folder").flatten().filter(|e| e.file_name().to_string_lossy().contains("recadrage")).collect();
    assert!(stray.is_empty(), "{stray:?}");
}

#[test]
#[ignore = "real Mac: AVFoundation reads a 10-minute medium written by ffmpeg (cargo xtask smoke)"]
fn a_mac_audio_track_that_starts_late_keeps_the_end_on_the_recordings_clock() {
    let Some(ffmpeg) = program("ffmpeg") else { return skip("ffmpeg not found (brew install ffmpeg)") };
    let temp = TempDir::new("trim-late");
    let media = temp.0.join("late.mp4");
    // The Mac-audio track starts 30 s after the others: the call ends at 150 s of the recording.
    write_recording(&ffmpeg, &media, 30.0);
    let stop = std::sync::atomic::AtomicBool::new(false);
    let levels = greffier_engines::levels::track_levels(&media, greffier_engines::levels::MAC_AUDIO_TRACK, &stop, &mut |_| {}).expect("levels").expect("a Mac-audio track");
    let end = greffier_core::trim::meeting_end(&levels, &[], greffier_core::trim::LEVEL_WINDOW, &Default::default()).expect("an end");
    eprintln!("late Mac audio: {} levels, proposed end {end:.2} s (call ends at {} s)", levels.len(), CALL_END + 30.0);
    assert!((CALL_END + 30.0..CALL_END + 40.0).contains(&end), "proposed end {end} s");
}

#[test]
#[ignore = "real Mac: AVFoundation cuts a 10-minute medium written by ffmpeg (cargo xtask smoke)"]
fn a_trim_cut_short_by_a_quit_leaves_the_original_and_nothing_else() {
    let Some(ffmpeg) = program("ffmpeg") else { return skip("ffmpeg not found (brew install ffmpeg)") };
    let temp = TempDir::new("trim-quit");
    let media = temp.0.join("réunion.mp4");
    write_recording(&ffmpeg, &media, 0.0);
    let folder = temp.0.join("Réunions");
    std::fs::create_dir_all(&folder).expect("meetings folder");
    let adapters = || Adapters { audio_levels: Box::new(MacAudioLevels), trimmer: Box::new(MacTrimmer), mp4_muxing: Box::new(MacMp4Muxer), trash: Box::new(FakeTrash::new()), ..demo::adapters() };
    let mut core = Greffier::open(&folder, adapters());
    let import = Import { recording: media.clone(), transcription: None, summary: None, start: DateTime::new(2026, 11, 24, 13, 48), title: "Réunion".into(), find_end: true };
    let id = core.execute(CoreCommand::Import(import)).expect("import").into_iter().find_map(|e| if let Event::MeetingImported(id) = e { Some(id) } else { None }).expect("imported");
    let copy = core.recording_file(id).expect("recording");
    let original = std::fs::read(&copy).expect("recording");
    let end = wait_for(&mut core, id, |e| if let Event::TrimProposed { end, .. } = e { Some(*end) } else { None });

    // The trim starts, and the app quits at once, the export under way.
    core.execute(CoreCommand::Trim { meeting: id, start: 0.0, end }).expect("trim");
    drop(core);
    std::thread::sleep(Duration::from_secs(2));

    let core = Greffier::launch(&folder, adapters());
    let staging = copy.parent().expect("folder").join(greffier_core::trim::STAGING_FOLDER);
    assert!(!staging.exists(), "the leftovers are cleaned up at launch");
    assert_eq!(std::fs::read(&copy).expect("recording"), original, "the original is whole");
    let reread = core.meetings().iter().find(|m| m.folder_name == copy.parent().unwrap().file_name().unwrap().to_string_lossy()).expect("meeting");
    assert!((reread.duration - LENGTH).abs() < 1.0, "{}", reread.duration);
}

/// A long recording: the levels must stay on the recording's clock to the end.
const LONG_CALL_END: f64 = 4500.0;
const LONG_LENGTH: f64 = 5400.0;

#[test]
#[ignore = "real Mac: ffmpeg writes a 90-minute medium, AVFoundation reads it (cargo xtask smoke)"]
fn the_levels_of_a_long_recording_stay_on_its_clock() {
    let Some(ffmpeg) = program("ffmpeg") else { return skip("ffmpeg not found (brew install ffmpeg)") };
    let temp = TempDir::new("trim-long");
    let media = temp.0.join("long.mp4");
    // 90 minutes, a 32×32 picture at 1 fps; the Mac audio holds a call until 75 min (1.5 s of tone,
    // 0.5 s of silence) broken by a 10 s silence before every 20 minutes, then digital silence.
    let started = Instant::now();
    let mac_audio = format!("aevalsrc='lt(t,{LONG_CALL_END})*lt(mod(t,2),1.5)*lt(mod(t,1200),1190)*0.3*sin(2*PI*440*t)':s=48000:d={LONG_LENGTH}");
    let out = Command::new(&ffmpeg)
        .args(["-y", "-v", "error"])
        .args(["-f", "lavfi", "-i", &format!("color=c=gray:s=32x32:r=1:d={LONG_LENGTH}")])
        .args(["-f", "lavfi", "-i", &format!("sine=f=330:r=48000:d={LONG_LENGTH}")])
        .args(["-f", "lavfi", "-i", &format!("anoisesrc=a=0.001:r=48000:d={LONG_LENGTH}")])
        .args(["-f", "lavfi", "-i", &mac_audio])
        .args(["-map", "0:v", "-map", "1:a", "-map", "2:a", "-map", "3:a"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "2", "-pix_fmt", "yuv420p"])
        .args(["-c:a", "aac", "-ac", "2", "-b:a", "64k"])
        .arg(&media)
        .output()
        .expect("ffmpeg");
    assert!(out.status.success(), "ffmpeg: {}", String::from_utf8_lossy(&out.stderr));
    eprintln!("written in {:.0} s", started.elapsed().as_secs_f64());

    let started = Instant::now();
    let stop = std::sync::atomic::AtomicBool::new(false);
    let levels = greffier_engines::levels::track_levels(&media, greffier_engines::levels::MAC_AUDIO_TRACK, &stop, &mut |_| {}).expect("levels").expect("a Mac-audio track");
    eprintln!("read in {:.1} s: {} windows for {LONG_LENGTH} s", started.elapsed().as_secs_f64(), levels.len());
    // The call resumes at each 20-minute mark: where the levels say it does.
    let window = greffier_core::trim::LEVEL_WINDOW;
    for mark in [1200.0, 2400.0, 3600.0] {
        let from = ((mark - 5.0) / window) as usize;
        let onset = (from..levels.len()).find(|&i| levels[i] > -50.0).expect("the call resumes") as f64 * window;
        eprintln!("call resumes at {mark} s: levels say {onset:.1} s ({:+.1} s)", onset - mark);
        assert!((onset - mark).abs() < 1.0, "at {mark} s the levels say {onset} s");
    }
    let end = greffier_core::trim::meeting_end(&levels, &[], window, &Default::default()).expect("an end");
    eprintln!("proposed end {end:.1} s (call ends at {LONG_CALL_END} s, + 5 s of margin)");
    assert!((end - (LONG_CALL_END + 5.0)).abs() < 1.0, "proposed end {end} s");
}

/// Moves the core's time until an event of this meeting gives a value (at most two minutes).
fn wait_for<T>(core: &mut Greffier, id: MeetingId, mut pick: impl FnMut(&Event) -> Option<T>) -> T {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(120) {
        for e in core.advance(0.05) {
            let ours = matches!(&e, Event::TrimProposed { meeting, .. } | Event::TrimFailed { meeting, .. } if *meeting == id) || e == Event::Trimmed(id);
            if ours && let Some(v) = pick(&e) {
                return v;
            }
        }
        if core.trim(id).is_none() {
            panic!("the trim settled without the expected event");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("nothing after two minutes: {:?}", core.trim(id));
}

/// A Greffier-shaped recording: 160×90 H.264 video at 30 fps (a key frame every 2 s), then three
/// AAC tracks at 48 kHz: the mix and the microphone (a tone and a faint noise, all along), and
/// the Mac audio: speech-like bursts (1.5 s of tone, 0.5 s of silence) until the call ends, then
/// digital silence, but for a 1 s notification. The Mac-audio track starts `mac_audio_offset`
/// seconds after the others.
fn write_recording(ffmpeg: &Path, file: &Path, mac_audio_offset: f64) {
    let mac_audio = format!("aevalsrc='if(lt(t,{CALL_END}),0.3*sin(2*PI*440*t)*lt(mod(t,2),1.5),if(between(t,{BLIP_AT},{}),0.3*sin(2*PI*880*t),0))':s=48000:d={LENGTH}", BLIP_AT + 1.0);
    let out = Command::new(ffmpeg)
        .args(["-y", "-v", "error"])
        .args(["-f", "lavfi", "-i", &format!("testsrc2=s=160x90:r=30:d={LENGTH}")])
        .args(["-f", "lavfi", "-i", &format!("sine=f=330:r=48000:d={LENGTH}")])
        .args(["-f", "lavfi", "-i", &format!("anoisesrc=a=0.01:r=48000:d={LENGTH}")])
        .args(["-itsoffset", &mac_audio_offset.to_string(), "-f", "lavfi", "-i", &mac_audio])
        .args(["-map", "0:v", "-map", "1:a", "-map", "2:a", "-map", "3:a"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "60", "-pix_fmt", "yuv420p"])
        .args(["-c:a", "aac", "-ac", "2", "-b:a", "96k"])
        .args(["-metadata", &format!("creation_time={CREATION_TIME}")])
        .arg(file)
        .output()
        .expect("ffmpeg");
    assert!(out.status.success(), "ffmpeg: {}", String::from_utf8_lossy(&out.stderr));
}

/// ffprobe's view of the file: streams and container.
fn probe(ffprobe: &Path, file: &Path) -> Value {
    let out = Command::new(ffprobe).args(["-v", "error", "-print_format", "json", "-show_streams", "-show_format"]).arg(file).output().expect("ffprobe");
    assert!(out.status.success(), "ffprobe cannot read {}: {}", file.display(), String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).expect("ffprobe JSON")
}

fn number(v: &Value) -> f64 {
    v.as_str().and_then(|s| s.parse().ok()).or_else(|| v.as_f64()).unwrap_or_else(|| panic!("not a number: {v}"))
}

/// Says why the test checks nothing on this Mac (`cargo xtask smoke` lists these lines).
fn skip(why: &str) {
    eprintln!("SKIPPED: {why}");
}

/// A program from the PATH, or from Homebrew (an IDE may not have the terminal's PATH).
fn program(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect::<Vec<_>>()).unwrap_or_default();
    path.into_iter().chain(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from)).map(|d| d.join(name)).find(|p| p.is_file())
}

/// A temporary folder, removed afterwards unless the test failed (its files are then kept to
/// look at, and the path is printed).
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> TempDir {
        let path = std::env::temp_dir().join(format!("greffier-smoke-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("temporary folder");
        TempDir(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("kept for inspection: {}", self.0.display());
        } else {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
