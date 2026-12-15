//! The core's test bench: a recordings folder in a temporary directory, fake adapters fed with
//! hand-written data, commands, then we look at the state and the files. No test depends on the
//! core's internal structure.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use greffier_core::adapters::{Adapters, SummarySpeaker, ReviewResult, SummaryResult};
use greffier_core::fake::{FakeCapture, FakeTrash, FakeClock, FakeResources, FakeAgent, FakeDiarizer, FakeTranscriber};
use greffier_core::{Command, DateTime, Stage, Event, Greffier, RecordingId, Word, Recording, Status, SpeakerTurn};

/// Simulated duration of each stage of the fake adapters, in seconds.
pub const STAGE_DURATION: f64 = 1.0;

pub const SUMMARY: &str = "## En bref\n\nAlexandre salue l'équipe.\n\n## Participants\n\n- **SPEAKER_00 — Alexandre**\n- **SPEAKER_01 — Khalid**\n\n## Sujets abordés\n\n### Salutations (0:00:00)\n\n- Bonjour.\n\n## Décisions\n\n- (0:00:03) On se revoit demain.\n\n## Actions\n\n- [ ] **Alexandre** — préparer la démo — lundi\n- [ ] **Khalid** — relire la PR\n\n## Questions ouvertes\n\n- Aucune.\n";

pub fn word(start: f64, end: f64, text: &str) -> Word {
    Word { start, end, text: text.into(), confidence: 0.9, speaker: None }
}

pub fn turn(start: f64, end: f64, speaker: &str) -> SpeakerTurn {
    SpeakerTurn { start, end, speaker: speaker.into() }
}

/// Two utterances: SPEAKER_00 says hello, SPEAKER_01 answers.
pub fn words() -> Vec<Word> {
    vec![word(0.0, 0.5, "Bonjour"), word(0.5, 0.8, "à"), word(0.8, 1.5, "tous."), word(3.0, 3.4, "Salut"), word(3.4, 4.0, "Alexandre.")]
}

pub fn turns() -> Vec<SpeakerTurn> {
    vec![turn(0.0, 1.6, "SPEAKER_00"), turn(2.9, 4.1, "SPEAKER_01")]
}

pub fn summary_result() -> SummaryResult {
    SummaryResult {
        session: Some("session-bilan".into()),
        title: "Point d'équipe : démo".into(),
        brief: "Alexandre salue l'équipe.".into(),
        actions: vec!["Alexandre — préparer la démo — lundi".into(), "Khalid — relire la PR".into()],
        speakers: vec![
            SummarySpeaker { speaker: "SPEAKER_00".into(), proposed_name: "Alexandre".into(), justification: "Khalid l'appelle Alexandre à 0:00:03.".into(), same_voice_as: None },
            SummarySpeaker { speaker: "SPEAKER_01".into(), proposed_name: "Khalid".into(), justification: "Répond à Alexandre.".into(), same_voice_as: None },
        ],
    }
}

/// An agent that corrects nothing and writes the given summary.
pub fn agent(summary: &'static str) -> FakeAgent {
    FakeAgent::new(
        STAGE_DURATION,
        |_| Ok(ReviewResult::default()),
        STAGE_DURATION,
        move |_| Ok((summary.to_string(), summary_result())),
    )
}

pub fn adapters() -> Adapters {
    Adapters {
        capture: Box::new(FakeCapture::new(1.0, 0.0)),
        transcriber: Box::new(FakeTranscriber::fixed(STAGE_DURATION, words())),
        diarizer: Box::new(FakeDiarizer::fixed(STAGE_DURATION, turns())),
        agent: Box::new(agent(SUMMARY)),
        resources: Box::new(FakeResources::ready()),
        clock: Box::new(FakeClock(DateTime::new(2026, 11, 21, 14, 2))),
        trash: Box::new(FakeTrash::new()),
        mp4_muxing: Box::new(greffier_core::fake::FakeMp4Muxer),
        audio_levels: Box::new(greffier_core::fake::FakeAudioLevels::none()),
        trimmer: Box::new(greffier_core::fake::FakeTrimmer::new(STAGE_DURATION)),
    }
}

pub struct Bench {
    pub greffier: Greffier,
    pub folder: PathBuf,
}

impl Bench {
    pub fn new() -> Bench {
        Bench::with(adapters())
    }

    pub fn with(adapters: Adapters) -> Bench {
        let folder = temp_folder();
        let greffier = Greffier::open(&folder, adapters);
        Bench { greffier, folder }
    }

    /// The core on a copy of the sample recordings folder (`tests/fixtures/recordings-folder`).
    pub fn on_fixtures() -> Bench {
        let folder = temp_folder();
        copy_to(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/recordings-folder"), &folder);
        let greffier = Greffier::open(&folder, adapters());
        Bench { greffier, folder }
    }

    /// The core on the same recordings as Greffier wrote them before ADR 0008 (see
    /// [`to_old_names`]), opened and not launched: nothing is converted yet.
    pub fn on_old_fixtures() -> Bench {
        let mut bench = Bench::on_fixtures();
        to_old_names(&bench.folder);
        bench.greffier = Greffier::open(&bench.folder, adapters());
        bench
    }

    /// Restarts the core on the same recordings folder, as at the app's next launch.
    pub fn reopen(&mut self) {
        self.greffier = Greffier::launch(&self.folder, adapters());
    }

    /// [`Bench::reopen`] with these adapters.
    pub fn reopen_with(&mut self, adapters: Adapters) {
        self.greffier = Greffier::launch(&self.folder, adapters);
    }

    /// The recording whose folder has this name.
    pub fn named_recording(&self, name: &str) -> &Recording {
        let names: Vec<&str> = self.greffier.recordings().iter().map(|r| r.folder_name.as_str()).collect();
        self.greffier.recordings().iter().find(|r| r.folder_name == name).unwrap_or_else(|| panic!("no recording « {name} » among {names:?}"))
    }

    pub fn execute(&mut self, command: Command) -> Vec<Event> {
        let name = format!("{command:?}");
        self.greffier.execute(command).unwrap_or_else(|e| panic!("{name} rejected: {e}"))
    }

    /// Advances time in 0.1 s steps, as the UI would.
    pub fn advance(&mut self, seconds: f64) -> Vec<Event> {
        let mut events = Vec::new();
        let step = (seconds / 0.1).round() as usize;
        for _ in 0..step {
            events.extend(self.greffier.advance(0.1));
        }
        events
    }

    /// Advances until `end` is true (at most 60 s), noting the stages gone through.
    pub fn advance_until(&mut self, id: RecordingId, end: impl Fn(&Status) -> bool) -> Vec<Stage> {
        let mut stages = Vec::new();
        for _ in 0..600 {
            if let Status::Running { stage, .. } = self.recording(id).status
                && stages.last() != Some(&stage)
            {
                stages.push(stage);
            }
            if end(&self.recording(id).status) {
                return stages;
            }
            self.greffier.advance(0.1);
        }
        panic!("still {:?} after 60 s", self.recording(id).status);
    }

    /// Captures a recording of `duration` seconds (fake capture in real time), without processing it.
    pub fn record(&mut self, duration: f64) -> RecordingId {
        self.execute(Command::StartCapture);
        self.advance(duration);
        self.finish_capture()
    }

    /// Stops the running capture; returns the captured recording.
    pub fn finish_capture(&mut self) -> RecordingId {
        let events = self.execute(Command::StopCapture);
        events
            .iter()
            .find_map(|e| match e {
                Event::RecordingCaptured(id) => Some(*id),
                _ => None,
            })
            .expect("the captured recording")
    }

    /// A recording captured and not yet processed.
    pub fn recording_to_process(&mut self) -> RecordingId {
        self.execute(Command::ChangeSettings(greffier_core::Settings { process_on_stop: false, ..self.greffier.settings().clone() }));
        self.record(5.0)
    }

    pub fn recording(&self, id: RecordingId) -> &Recording {
        self.greffier.recording(id).expect("known recording")
    }

    /// The search cache next to the recordings folder (deleted with it), given to the core as the
    /// app does at launch with the one in its folder.
    pub fn enable_search_cache(&mut self) -> PathBuf {
        let cache = self.folder.with_extension("search");
        self.execute(Command::ChangeSettings(greffier_core::Settings { search_cache: Some(cache.clone()), ..self.greffier.settings().clone() }));
        cache
    }

    pub fn read(&self, path: &Path) -> String {
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }
}

/// Gives the files of every recording in `root` the names, and the sheets the key, they had before
/// ADR 0008. The media are an hour old: nothing is writing them.
pub fn to_old_names(root: &Path) {
    let an_hour_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    for folder in std::fs::read_dir(root).expect("recordings").flatten().filter(|f| f.path().is_dir()) {
        for file in std::fs::read_dir(folder.path()).expect("recording").flatten() {
            let name = file.file_name().into_string().expect("name");
            let path = file.path();
            if name.ends_with(" - fiche.md") {
                let md = std::fs::read_to_string(&path).expect("sheet");
                let md = md.replace("\nsessions_claude:", "\nsessions:").replace("[Média](", "[Enregistrement](").replace(" - média.", " - enregistrement.");
                std::fs::write(&path, md).expect("sheet");
                std::fs::rename(&path, path.with_file_name(name.replace(" - fiche.md", " - réunion.md"))).expect("sheet");
            } else if let Some((name, extension)) = name.rsplit_once(" - média.") {
                let old = path.with_file_name(format!("{name} - enregistrement.{extension}"));
                std::fs::rename(&path, &old).expect("media");
                set_modified(&old, an_hour_ago);
            }
        }
    }
}

pub fn set_modified(file: &Path, time: std::time::SystemTime) {
    std::fs::File::options().append(true).open(file).and_then(|f| f.set_modified(time)).expect("modification date");
}

fn temp_folder() -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let folder = std::env::temp_dir().join(format!("greffier-bench-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("temporary folder");
    folder
}

fn copy_to(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("copying fixtures");
    for input in std::fs::read_dir(from).expect("fixtures") {
        let input = input.expect("fixture");
        let target = to.join(input.file_name());
        if input.file_type().expect("type").is_dir() {
            copy_to(&input.path(), &target);
        } else {
            std::fs::copy(input.path(), target).expect("copying a fixture");
        }
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
        let _ = std::fs::remove_dir_all(self.folder.with_extension("search"));
    }
}
