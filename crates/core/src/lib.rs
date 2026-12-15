//! Greffier's core, without a UI.
//!
//! [`Greffier`] owns the state of the recordings, the capture and the processing queue. It is
//! driven by [`Command`]s ([`Greffier::execute`]) and time is moved forward with
//! [`Greffier::advance`]; both return [`Event`]s. The UI only reads the state
//! (`recordings`, `capture`…) and calls these two functions.
//!
//! Everything that leaves the process goes through the [`adapters`]: capture, transcriber,
//! diarizer, agent, resources, trash, MP4 muxing, audio levels and trim (and the clock). The core only knows these
//! interfaces; the real adapters live in other crates (`greffier-tools`: the `claude` CLI,
//! curl, uv; `greffier-engines`: whisper.cpp, pyannote; `greffier-capture`: ScreenCaptureKit,
//! trash, MP4 muxing, trim). The app's resources (models, private Python, `claude` check) are
//! described in [`resources`].

#![forbid(unsafe_code)]

pub mod adapters;
pub mod attribution;
pub mod summary;
pub mod folder;
pub mod identifier;
pub mod fake;
pub mod demo;
pub mod lexicon;
pub mod search;
pub mod settings;
pub mod resources;
pub mod trim;
mod recording;
mod rejection;
mod deletion;
mod old_names;
mod watch;
mod time;
mod title;

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;

use adapters::*;
pub use folder::{RecordingsFolder, Role};
pub use recording::*;
pub use rejection::{Operation, Reason, Rejection};
pub use time::*;

/// The settings that change the core's behavior.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Put the recording in the processing queue as soon as the capture stops.
    pub process_on_stop: bool,
    pub sources: Sources,
    /// The lexicon (`lexique.md` in the app folder). Its Vocabulaire section is given to the
    /// transcriber; it is reread at the start of each transcription. Missing or unreadable: no
    /// vocabulary.
    pub lexicon: Option<PathBuf>,
    /// The folders open to the summary agent besides the recordings folder (notes, projects…).
    pub context_folders: Vec<PathBuf>,
    /// The search cache folder (`recherche/` in the app folder): the index is kept there from
    /// one launch to the next, and rebuilt if missing. Without it, the index stays in memory.
    pub search_cache: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { process_on_stop: true, sources: Sources::default(), lexicon: None, context_folders: Vec::new(), search_cache: None }
    }
}

/// How the user resolves a passage to check.
#[derive(Clone, Debug, PartialEq)]
pub enum Resolution {
    AcceptHypothesis,
    KeepOriginal,
    Correct(String),
    /// Puts the passage back to pending.
    Reopen,
}

/// Everything that can be asked of the core.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    StartCapture,
    StopCapture,
    AddMarker,
    /// The speaker count given during the capture (`None`: detected).
    CaptureSpeakerCount(Option<u8>),
    /// The speaker count given before processing (`None`: detected).
    SpeakerCount { recording: RecordingId, number: Option<u8> },
    /// Puts the recording in the queue, from the first stage it is missing.
    Process(RecordingId),
    /// The user keeps a recording offered for deletion ([`Event::DeletionProposed`]): it is
    /// queued as a longer recording is at stop, if [`Settings::process_on_stop`] is set. Changes
    /// nothing if it is no longer to process (already queued, processed by hand…).
    KeepShortRecording(RecordingId),
    /// Puts the recording back in the queue from this stage; the following ones are redone too.
    Redo { recording: RecordingId, stage: Stage },
    /// Stops processing (or takes the recording out of the queue): it goes back to to-process.
    StopProcessing(RecordingId),
    /// Moves the recording's folder to the Mac's trash and forgets it (rejected if the trash
    /// refuses).
    Delete(RecordingId),
    /// Confirms or corrects a speaker's name (the one replacing it if it is merged).
    NameSpeaker { recording: RecordingId, speaker: usize, name: String },
    /// `speaker` is the same voice as `into`, which replaces it everywhere (merges followed on
    /// both sides) and takes its name if it has none.
    MergeSpeakers { recording: RecordingId, speaker: usize, into: usize },
    /// Undoes the merge of `speaker`: it gets its utterances back, without a name.
    SplitSpeaker { recording: RecordingId, speaker: usize },
    /// Resolves a passage to check: its utterance's text takes the hypothesis or the correction
    /// (reopening puts the excerpt back), and both transcriptions are rewritten, without the marking.
    Resolve { recording: RecordingId, passage: usize, resolution: Resolution },
    /// Corrects by hand one or more words of an utterance, whose new text is `text`. The change,
    /// widened to whole words, is kept as a manual correction (and reapplied if the review is
    /// redone). A passage to check is resolved with [`Command::Resolve`].
    CorrectUtterance { recording: RecordingId, utterance: usize, text: String },
    /// Checks or unchecks the `action`-th checkbox of the summary.
    CheckAction { recording: RecordingId, action: usize, done: bool },
    /// The recording was opened: it is no longer new.
    MarkRead(RecordingId),
    /// Pins the recording (listed first in the sidebar) or unpins it. Allowed whatever its status.
    Pin { recording: RecordingId, pinned: bool },
    /// Changes the title: the folder and its files are renamed, links included. Rejected during
    /// a stage (the adapter writes into the folder).
    ChangeTitle { recording: RecordingId, title: String },
    ChangeSettings(Settings),
    /// Downloads, installs and checks the missing resources.
    InstallResources,
    /// Shows the macOS prompt for this permission.
    RequestPermission(Permission),
    /// Reruns the resource checks (the `claude` CLI) without downloading anything.
    CheckResources,
    /// Adds a recording from existing files, copied into a new recording folder (see
    /// [`Greffier::propose_import`]).
    Import(folder::Import),
    /// Trims the media of a recording not processed yet to the part between `start` and `end`
    /// (in seconds): the proposed end ([`Event::TrimProposed`]), moved or not, or a range chosen
    /// by hand. The trimmed media takes the original's place, which goes to the Trash; the
    /// recording then goes on as it would have ([`Event::Trimmed`]). Keeping the whole media
    /// is a [`Command::DeclineTrim`]. Rejected once a stage is done.
    Trim { recording: RecordingId, start: f64, end: f64 },
    /// Declines the proposed end, or stops looking for it, or cancels a trim asked by hand: the
    /// media stays whole, and the recording goes on as it would have (queued if it stopped with
    /// [`Settings::process_on_stop`]).
    DeclineTrim(RecordingId),
    /// The user asks to trim a recording not processed yet (« Recadrer… »): its end is looked for
    /// on its Mac-audio track, whatever the media's length, and proposed
    /// ([`Event::TrimProposed`]); if none is found, the user places it by hand
    /// ([`trim::TrimState::NotFound`]). Processing stays the user's afterwards.
    FindEnd(RecordingId),
}

/// What happened in the core that the UI may want to announce.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    RecordingCaptured(RecordingId),
    /// The capture stopped on its own, or stopping it failed: the recording is kept as
    /// "capture interrupted" with what was captured, and can be processed.
    CaptureInterrupted { recording: RecordingId, message: String },
    /// The capture lasted less than [`MIN_DURATION`]: probably a false start, which the UI
    /// offers to delete. The recording is not queued in the meantime: it is processed (if
    /// [`Settings::process_on_stop`]) once kept with [`Command::KeepShortRecording`], and stays
    /// to process if no answer comes (the app quits).
    DeletionProposed(RecordingId),
    RecordingImported(RecordingId),
    StageDone { recording: RecordingId, stage: Stage },
    StageFailed { recording: RecordingId, stage: Stage, message: String },
    SummaryReady { recording: RecordingId, title: String },
    ResourcesInstalled,
    InstallationFailed(String),
    /// A recording file could not be written to the recordings folder.
    WriteFailed { recording: RecordingId, message: String },
    /// A recording file changed outside the app: the recording was reread.
    RecordingReread(RecordingId),
    /// A recording folder appeared outside the app.
    RecordingAppeared(RecordingId),
    /// The recording's folder disappeared outside the app: it is no longer in the list.
    RecordingDisappeared(RecordingId),
    /// The meeting's end was found on the Mac-audio track of a recording not processed yet, long
    /// before the end of its media ([`trim::meeting_end`]). It is not queued in the meantime:
    /// it waits for [`Command::Trim`] or [`Command::DeclineTrim`], and stays to process if no
    /// answer comes (the app quits).
    TrimProposed { recording: RecordingId, end: f64 },
    /// The search for a meeting's end is over without one: no long silence after the meeting,
    /// or no Mac-audio track. The recording goes on, or (asked by hand) waits for the user to place
    /// the end.
    NoEndFound(RecordingId),
    /// The Mac-audio track could not be read: as [`Event::NoEndFound`], with why.
    EndSearchFailed { recording: RecordingId, message: String },
    /// The media was trimmed: the recording's duration, markers and files follow it.
    Trimmed(RecordingId),
    /// The trim failed: the original media is intact, the proposal stays open.
    TrimFailed { recording: RecordingId, message: String },
}

/// Below this duration (in seconds), a recording is offered for deletion.
pub const MIN_DURATION: f64 = 60.0;

fn impossible<T>(reason: Reason) -> Result<T, Rejection> {
    Err(Rejection::Impossible(reason))
}

/// What must stay awake, and why (see [`Greffier::keep_mac_awake`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wake {
    /// The name of the sleep-prevention assertion ("Greffier enregistre une réunion").
    pub reason: &'static str,
    /// The display too: once the display is off, ScreenCaptureKit captures nothing. Otherwise,
    /// only the Mac stays awake and the display can turn off.
    pub screen: bool,
}

/// The capture in progress.
#[derive(Clone, Debug, PartialEq)]
pub struct LiveCapture {
    pub start: DateTime,
    /// Recorded duration, in seconds.
    pub duration: f64,
    pub levels: Levels,
    /// Times of the markers added.
    pub markers: Vec<f64>,
    pub speaker_count: Option<u8>,
    pub folder_name: String,
    /// The recorded sources (those of the settings at start).
    pub sources: Sources,
}

enum Part<T> {
    Running(BoxedTask<T>),
    Done(T),
}

impl<T> Part<T> {
    fn poll(&mut self, elapsed: f64) -> Result<f64, String> {
        let a = match self {
            Part::Running(t) => t.poll(elapsed),
            Part::Done(_) => return Ok(1.0),
        };
        match a {
            TaskProgress::Running(p) => Ok(p),
            TaskProgress::Done(v) => {
                *self = Part::Done(v);
                Ok(1.0)
            }
            TaskProgress::Failed(e) => Err(e),
        }
    }
    fn stop(&mut self) {
        if let Part::Running(t) = self {
            t.stop();
        }
    }
    fn on_done(&self) -> bool {
        matches!(self, Part::Done(_))
    }
    fn take(self) -> Option<T> {
        match self {
            Part::Done(v) => Some(v),
            Part::Running(_) => None,
        }
    }
}

enum Job {
    /// Transcription and diarization run in parallel.
    Transcription { words: Part<Vec<Word>>, turns: Part<Vec<SpeakerTurn>> },
    Review(Part<ReviewResult>),
    Summary { result: Part<SummaryResult> },
}

impl Job {
    fn stage(&self) -> Stage {
        match self {
            Job::Transcription { .. } => Stage::Transcription,
            Job::Review(_) => Stage::Review,
            Job::Summary { .. } => Stage::Summary,
        }
    }
    fn stop(&mut self) {
        match self {
            Job::Transcription { words, turns } => {
                words.stop();
                turns.stop();
            }
            Job::Review(p) => p.stop(),
            Job::Summary { result, .. } => result.stop(),
        }
    }
}

struct Processing {
    recording: RecordingId,
    job: Job,
}

enum StageOutput {
    Transcription(Vec<Word>, Vec<SpeakerTurn>),
    Review(ReviewResult),
    Summary(SummaryResult),
}

/// Greffier's core.
pub struct Greffier {
    folder: RecordingsFolder,
    adapters: Adapters,
    settings: Settings,
    /// Most recent first.
    recordings: Vec<Recording>,
    next_id: RecordingId,
    capture: Option<LiveCapture>,
    /// The pending recordings, in the order they will be processed.
    file: VecDeque<RecordingId>,
    processing: Option<Processing>,
    installation: Option<BoxedTask<()>>,
    verification: Option<BoxedTask<()>>,
    /// The state of the resources, reread on each advance.
    resources: Vec<Resource>,
    /// The fingerprint of each recording folder at the core's last pass (see
    /// [`Greffier::rescan_folder`]).
    fingerprints: HashMap<String, folder::watch::Fingerprints>,
    /// The search index (see [`Greffier::search`], ⌘K, and [`Greffier::find`], the agents').
    index: search::Index,
    /// The recordings held while their trim is pending (see [`Greffier::trim`]).
    trims: Vec<trim::PendingTrim>,
    /// The recording whose media the player has open ([`Greffier::media_to_play`]).
    played: Option<RecordingId>,
}

impl Greffier {
    /// The core on a recordings folder, with the recordings it already contains. Opening writes
    /// nothing: the command line opens the folder this way to read it, while the app may be
    /// working in it (a trim under way, say).
    pub fn open(folder: impl Into<PathBuf>, adapters: Adapters) -> Greffier {
        let folder = RecordingsFolder::new(folder);
        let recordings = folder.read_all(1);
        Greffier::with_recordings(folder.root(), adapters, recordings)
    }

    /// The core of the process that works in the recordings folder (the app, at launch): what an
    /// interrupted trim left behind is cleaned up first (ADR 0007), the files that still bear their
    /// old names are renamed (ADR 0008: nothing uses them yet), then the folder is opened.
    pub fn launch(folder: impl Into<PathBuf>, adapters: Adapters) -> Greffier {
        let folder = RecordingsFolder::new(folder);
        let names = folder.names();
        let recovered: Vec<String> = names.iter().filter(|name| folder.recover_trim(name)).cloned().collect();
        for name in &names {
            folder.convert(name, false);
        }
        let mut greffier = Greffier::open(folder.root(), adapters);
        greffier.match_durations_to_media(&recovered);
        greffier
    }

    /// The core with already known recordings (the prototype's fake data).
    pub fn with_recordings(folder: impl Into<PathBuf>, adapters: Adapters, mut recordings: Vec<Recording>) -> Greffier {
        let mut file = VecDeque::new();
        for r in &mut recordings {
            if let Status::Running { stage, .. } = r.status {
                r.status = Status::Pending(stage);
            }
            if let Status::Pending(_) = r.status {
                file.push_back(r.id);
            }
        }
        let next_id = recordings.iter().map(|r| r.id + 1).max().unwrap_or(1);
        let mut adapters = adapters;
        let resources = adapters.resources.state();
        let folder = RecordingsFolder::new(folder);
        let fingerprints = folder.all_fingerprints();
        let mut greffier = Greffier {
            folder,
            adapters,
            settings: Settings::default(),
            recordings,
            next_id,
            capture: None,
            file,
            processing: None,
            installation: None,
            verification: None,
            resources,
            fingerprints,
            index: search::Index::default(),
            trims: Vec::new(),
            played: None,
        };
        greffier.indexer();
        greffier
    }

    // --- Reading the state ---------------------------------------------------------------

    pub fn recordings(&self) -> &[Recording] {
        &self.recordings
    }

    pub fn recording(&self, id: RecordingId) -> Option<&Recording> {
        self.recordings.iter().find(|r| r.id == id)
    }

    pub fn capture(&self) -> Option<&LiveCapture> {
        self.capture.as_ref()
    }

    /// The capture page's preview: the latest picture of the screen being recorded, if newer
    /// than the picture `after` ([`Capture::preview`]); only while capturing the screen.
    pub fn preview(&mut self, after: u64) -> Option<PreviewFrame> {
        if !self.capture.as_ref()?.sources.screen {
            return None;
        }
        self.adapters.capture.preview(after)
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// A recording's folder on disk.
    pub fn recording_folder(&self, id: RecordingId) -> Option<PathBuf> {
        self.recording(id).map(|r| self.folder.folder(&r.folder_name))
    }

    /// A recording's media file, if it exists (an imported media file that could not be muxed
    /// to MP4 keeps its extension).
    pub fn media_file(&self, id: RecordingId) -> Option<PathBuf> {
        self.recording(id).and_then(|r| self.folder.media(&r.folder_name))
    }

    /// A recording's media file, ready for the player: a video imported before Greffier gave
    /// it a picture from 0 is repaired first, once, in place ([`folder::mp4::fill_leading_video_gap`]),
    /// and Greffier notes its own write so that the folder's next rescan does not take it for a
    /// change made outside the app. From then on the player has the file open: it keeps its name
    /// until [`Greffier::media_closed`], or until another recording's media is asked for.
    pub fn media_to_play(&mut self, id: RecordingId) -> Option<PathBuf> {
        self.media_closed();
        self.convert_unless_in_use(id, false);
        let file = self.media_file(id)?;
        self.played = Some(id);
        if folder::mp4::fill_leading_video_gap(&file).unwrap_or(false) {
            let name = self.recording(id)?.folder_name.clone();
            self.note_end(&name, &[Role::Media]);
        }
        Some(file)
    }

    /// The settings' lexicon, read now; without a lexicon (or unreadable), the bundled lexicon.
    fn lexicon_text(&self) -> String {
        self.settings.lexicon.as_ref().and_then(|c| std::fs::read_to_string(c).ok()).unwrap_or_else(|| lexicon::INITIAL_LEXICON.to_string())
    }

    /// What the lexicon counts (people, right words, known errors), for the settings.
    pub fn lexicon(&self) -> lexicon::Overview {
        lexicon::preview(&self.lexicon_text())
    }

    /// The lexicon's people, suggested for naming speakers.
    pub fn people(&self) -> Vec<String> {
        lexicon::people(&self.lexicon_text())
    }

    pub fn folder(&self) -> &RecordingsFolder {
        &self.folder
    }

    /// A recording's rank in the queue: 0 for the one being processed.
    pub fn rank(&self, id: RecordingId) -> Option<usize> {
        let running = self.processing.as_ref().map(|t| t.recording);
        running.into_iter().chain(self.file.iter().copied()).position(|x| x == id)
    }

    /// The estimated time until a queued recording's processing ends, in seconds: the rest of its
    /// own and that of the recordings ahead of it.
    pub fn time_remaining(&self, id: RecordingId) -> Option<f64> {
        let rank = self.rank(id)?;
        let running = self.processing.as_ref().map(|t| t.recording);
        running.into_iter().chain(self.file.iter().copied()).take(rank + 1).map(|x| self.recording(x).and_then(Recording::estimated_time_remaining)).sum()
    }

    pub fn today(&self) -> DateTime {
        self.adapters.clock.now()
    }

    /// The macOS permissions the sources need.
    pub fn permissions(&self) -> Permissions {
        self.adapters.capture.permissions()
    }

    /// The models, the Python environment and the `claude` check, with their state and the
    /// space they take.
    pub fn resources(&self) -> &[Resource] {
        &self.resources
    }

    pub fn installing(&self) -> bool {
        self.installation.is_some()
    }

    pub fn verification_in_progress(&self) -> bool {
        self.verification.is_some()
    }

    /// What the import window proposes for dropped or chosen files: the media, the transcription
    /// and the summary, the date and the title, to edit before sending [`Command::Import`].
    /// Writes nothing.
    pub fn propose_import(&self, files: &[PathBuf]) -> Result<folder::Import, Rejection> {
        folder::import::propose(files, |t| self.adapters.clock.to_local_time(t)).map_err(|e| Reason::Import(e).into())
    }

    /// True while time matters: capture, processing, queue, installation, resource check, or
    /// a trim running (the search for a meeting's end, or the trimmed copy being written).
    pub fn busy(&self) -> bool {
        self.capture.is_some() || self.processing.is_some() || !self.file.is_empty() || self.installation.is_some() || self.verification.is_some() || self.trims_running()
    }

    /// Why the Mac must not go to sleep automatically, while it must not: during a capture
    /// (the display too), and during processing (a recording running or pending in the queue). The
    /// UI turns it into a macOS sleep-prevention assertion.
    pub fn keep_mac_awake(&self) -> Option<Wake> {
        if self.capture.is_some() {
            Some(Wake { reason: "Greffier enregistre une réunion", screen: true })
        } else if self.processing.is_some() || !self.file.is_empty() {
            Some(Wake { reason: "Greffier traite un enregistrement", screen: false })
        } else {
            None
        }
    }

    // --- Commands ------------------------------------------------------------------------

    pub fn execute(&mut self, command: Command) -> Result<Vec<Event>, Rejection> {
        let mut ev = Vec::new();
        let affected = match &command {
            Command::SpeakerCount { recording, .. }
            | Command::Redo { recording, .. }
            | Command::NameSpeaker { recording, .. }
            | Command::MergeSpeakers { recording, .. }
            | Command::SplitSpeaker { recording, .. }
            | Command::Resolve { recording, .. }
            | Command::CorrectUtterance { recording, .. }
            | Command::CheckAction { recording, .. }
            | Command::Pin { recording, .. }
            | Command::Trim { recording, .. } => Some(*recording),
            Command::Process(id) | Command::KeepShortRecording(id) | Command::StopProcessing(id) | Command::MarkRead(id) | Command::DeclineTrim(id) | Command::FindEnd(id) => Some(*id),
            _ => None,
        };
        match command {
            Command::StartCapture => self.start_capture()?,
            Command::StopCapture => self.stop_capture(&mut ev)?,
            Command::AddMarker => {
                let Some(e) = &mut self.capture else { return impossible(Reason::NoCapture) };
                e.markers.push(e.duration);
                self.write_capture_sheet();
            }
            Command::CaptureSpeakerCount(n) => {
                let Some(e) = &mut self.capture else { return impossible(Reason::NoCapture) };
                e.speaker_count = n;
                self.write_capture_sheet();
            }
            Command::SpeakerCount { recording, number } => self.recording_mut(recording)?.speaker_count = number,
            Command::Process(id) => {
                self.check_no_pending_trim(id)?;
                let r = self.recording_mut(id)?;
                let stage = match &r.status {
                    Status::Failed { stage, .. } => *stage,
                    Status::ToProcess | Status::CaptureInterrupted => match r.completed_stage {
                        None => Stage::Transcription,
                        Some(e) => match e.next() {
                            Some(s) => s,
                            None => return impossible(Reason::AlreadyProcessed),
                        },
                    },
                    s => return impossible(Reason::CannotProcess(s.clone())),
                };
                self.enqueue(id, stage);
            }
            Command::KeepShortRecording(id) => {
                let r = self.recording_mut(id)?;
                if r.status == Status::ToProcess && r.completed_stage.is_none() && self.settings.process_on_stop {
                    self.enqueue(id, Stage::Transcription);
                }
            }
            Command::Redo { recording, stage } => {
                self.check_no_pending_trim(recording)?;
                let r = self.recording_mut(recording)?;
                if !r.can_redo(stage) {
                    return impossible(if r.status.in_queue() { Reason::AlreadyInQueue } else { Reason::EarlierStagesNotDone });
                }
                r.completed_stage = stage.previous();
                self.enqueue(recording, stage);
            }
            Command::StopProcessing(id) => {
                let r = self.recording_mut(id)?;
                if !r.status.in_queue() {
                    return impossible(Reason::NotProcessing);
                }
                r.status = Status::ToProcess;
                self.remove_from_queue(id);
            }
            Command::Delete(id) => self.delete(id)?,
            Command::NameSpeaker { recording, speaker, name } => {
                let name = name.trim();
                if name.is_empty() {
                    return impossible(Reason::EmptyName);
                }
                let r = self.recording_mut(recording)?;
                speaker_mut(r, speaker)?;
                // Naming a merged speaker names the one replacing it: a split leaves that name to
                // the one that stays, and the merged speaker finds its own again.
                r.name(speaker, name.to_string());
                let i = r.displayed_speaker(speaker);
                r.speakers[i].suggested_merge = None;
            }
            Command::MergeSpeakers { recording, speaker, into } => {
                let r = self.recording_mut(recording)?;
                speaker_mut(r, speaker)?;
                speaker_mut(r, into)?;
                let (i, j) = (r.displayed_speaker(speaker), r.displayed_speaker(into));
                if !r.merge(i, j) {
                    return impossible(Reason::SameVoice);
                }
                r.speakers[speaker].suggested_merge = None;
                r.speakers[i].suggested_merge = None;
            }
            Command::SplitSpeaker { recording, speaker } => {
                let r = self.recording_mut(recording)?;
                speaker_mut(r, speaker)?;
                if !r.split(speaker) {
                    return impossible(Reason::NotMerged);
                }
            }
            Command::Resolve { recording, passage, resolution } => {
                let r = self.recording_mut(recording)?;
                transcription_editable(r)?;
                resolve(r, passage, resolution)?;
            }
            Command::CorrectUtterance { recording, utterance, text } => {
                let r = self.recording_mut(recording)?;
                transcription_editable(r)?;
                correct_utterance(r, utterance, text)?;
            }
            Command::CheckAction { recording, action, done } => {
                let r = self.recording(recording).ok_or(Rejection::UnknownRecording(recording))?;
                if action >= summary::checkbox_count(&r.summary) {
                    return impossible(Reason::UnknownAction);
                }
                // The summary file is the agent's: only the checkbox is changed there, and it is authoritative.
                let name = r.folder_name.clone();
                let file = self.folder.tick_in_summary(&name, action, done)?;
                let r = self.recording_mut(recording)?;
                match file {
                    Some(md) => r.set_summary(md),
                    None => _ = summary::tick(&mut r.summary, action, done),
                }
                self.note_end(&name, &[Role::Summary]);
            }
            Command::MarkRead(id) => self.recording_mut(id)?.is_new = false,
            Command::Pin { recording, pinned } => self.recording_mut(recording)?.pinned = pinned,
            Command::ChangeTitle { recording, title } => {
                let title = title.trim();
                if title.is_empty() {
                    return impossible(Reason::EmptyTitle);
                }
                let r = self.recording_mut(recording)?;
                if matches!(r.status, Status::Running { .. }) {
                    return impossible(Reason::TitleWhileRunning);
                }
                if matches!(self.trim(recording), Some(trim::TrimState::Trimming { .. })) {
                    return impossible(Reason::TitleWhileTrimming);
                }
                let r = self.recording_mut(recording)?;
                r.title = title.to_string();
                self.rename_from_title(recording, &mut ev);
            }
            Command::ChangeSettings(r) => {
                let cache = (r.search_cache != self.settings.search_cache).then(|| r.search_cache.clone());
                self.settings = r;
                if let Some(cache) = cache {
                    self.use_search_cache(cache);
                }
            }
            Command::RequestPermission(a) => self.adapters.capture.request_permission(a),
            Command::InstallResources => {
                if self.installation.is_none() {
                    // Installation also reruns the checks.
                    if let Some(mut v) = self.verification.take() {
                        v.stop();
                    }
                    self.installation = Some(self.adapters.resources.install());
                    self.resources = self.adapters.resources.state();
                }
            }
            Command::CheckResources => {
                if self.installation.is_none() && self.verification.is_none() {
                    self.verification = Some(self.adapters.resources.check());
                    self.resources = self.adapters.resources.state();
                }
            }
            Command::Import(import) => {
                let id = self.next_id;
                let r = self.folder.import(&import, id, self.adapters.mp4_muxing.as_ref()).map_err(Reason::Import)?;
                // Files copied by Greffier are not changes made outside the app.
                self.note_end(&r.folder_name.clone(), &Role::ALL);
                self.next_id += 1;
                // Most recent first.
                let storage = self.recordings.iter().position(|x| x.start <= r.start).unwrap_or(self.recordings.len());
                self.recordings.insert(storage, r);
                ev.push(Event::RecordingImported(id));
                self.persist(id, &mut ev);
                // An import is processed when the user says so: only the proposal is waited for.
                if import.find_end {
                    self.look_for_end(id, trim::TrimOrigin::Imported, false);
                }
            }
            Command::Trim { recording, start, end } => self.start_trim(recording, start, end)?,
            Command::DeclineTrim(id) => self.decline_trim(id)?,
            Command::FindEnd(id) => self.find_end(id)?,
        }
        if let Some(id) = affected {
            self.persist(id, &mut ev);
        }
        self.indexer();
        Ok(ev)
    }

    /// Writes the recording's files (sheet, transcriptions) and notes those that are present.
    fn persist(&mut self, id: RecordingId, ev: &mut Vec<Event>) {
        let Some(r) = self.recording(id) else { return };
        let name = r.folder_name.clone();
        let result = self.folder.write_files(r);
        let (files, old_files) = (self.folder.present_roles(&name), self.folder.old_files(&name));
        if let Ok(r) = self.recording_mut(id) {
            r.files = files;
            r.old_files = old_files;
        }
        self.note_end(&name, result.as_deref().unwrap_or_default());
        if let Err(message) = result {
            ev.push(Event::WriteFailed { recording: id, message });
        }
    }

    fn recording_mut(&mut self, id: RecordingId) -> Result<&mut Recording, Rejection> {
        self.recordings.iter_mut().find(|r| r.id == id).ok_or(Rejection::UnknownRecording(id))
    }

    fn start_capture(&mut self) -> Result<(), Rejection> {
        if self.capture.is_some() {
            return impossible(Reason::AlreadyCapturing);
        }
        let sources = self.settings.sources;
        if sources.none_enabled() {
            return impossible(Reason::NoSource);
        }
        let permissions = self.adapters.capture.permissions();
        for a in sources.permissions() {
            match permissions.state(a) {
                PermissionState::Granted => {}
                PermissionState::ToRequest => {
                    self.adapters.capture.request_permission(a);
                    return impossible(Reason::PermissionRequested(a));
                }
                PermissionState::Denied => {
                    return impossible(Reason::PermissionDenied(a));
                }
            }
        }
        let start = self.adapters.clock.now();
        let name = self.folder.available_name(start, Kind::Meeting.french());
        self.folder.create(&name).map_err(|detail| Reason::Failed { what: Operation::CreateRecordingFolder, detail })?;
        let request = CaptureRequest { file: self.folder.file(&name, Role::Media), sources };
        self.adapters.capture.start(request).map_err(|detail| Reason::Failed { what: Operation::StartCapture, detail })?;
        self.capture = Some(LiveCapture { start, duration: 0.0, levels: Levels::default(), markers: vec![], speaker_count: None, folder_name: name, sources });
        self.write_capture_sheet();
        Ok(())
    }

    /// The sheet of the capture in progress, rewritten at each marker: if the app or the Mac
    /// stops dead, the recording is reread as "capture interrupted" with its markers and its
    /// speaker count (the duration then comes from the media's fragments already written).
    fn write_capture_sheet(&self) {
        let Some(e) = &self.capture else { return };
        let mut r = captured_recording(0, e, 0.0);
        r.status = Status::Capturing;
        let _ = self.folder.write(&r);
    }

    fn stop_capture(&mut self, ev: &mut Vec<Event>) -> Result<(), Rejection> {
        let Some(e) = self.capture.take() else { return impossible(Reason::NoCapture) };
        let duration = match self.adapters.capture.stop() {
            Ok(duration) => duration,
            Err(message) => {
                self.keep_interrupted_capture(&e, None, message, ev);
                return Ok(());
            }
        };
        let id = self.next_id;
        self.next_id += 1;
        self.recordings.insert(0, captured_recording(id, &e, duration));
        ev.push(Event::RecordingCaptured(id));
        if duration < MIN_DURATION {
            // Not queued while the user decides: a false start is neither transcribed nor sent to
            // the agent before being kept (`Command::KeepShortRecording`).
            ev.push(Event::DeletionProposed(id));
        } else if e.sources.mac_audio && self.look_for_end(id, trim::TrimOrigin::Stopped, self.settings.process_on_stop) {
            // Not queued while the end of the meeting is looked for, then proposed: a capture
            // left running for hours is not transcribed whole (`Command::Trim`).
        } else if self.settings.process_on_stop {
            self.enqueue(id, Stage::Transcription);
        }
        self.persist(id, ev);
        Ok(())
    }

    /// Keeps the recording of a capture that did not end normally, as "capture interrupted",
    /// with what was captured. The duration is the one the capture returned, otherwise that of
    /// the fragments already written, otherwise the last known one. It is not queued: it is
    /// processed whenever the user wants.
    fn keep_interrupted_capture(&mut self, e: &LiveCapture, duration: Option<f64>, message: String, ev: &mut Vec<Event>) {
        let file = self.folder.file(&e.folder_name, Role::Media);
        let duration = duration.or_else(|| folder::mp4_duration(&file)).unwrap_or(e.duration);
        let id = self.next_id;
        self.next_id += 1;
        let mut r = captured_recording(id, e, duration);
        r.status = Status::CaptureInterrupted;
        self.recordings.insert(0, r);
        ev.push(Event::CaptureInterrupted { recording: id, message });
        self.persist(id, ev);
    }

    fn enqueue(&mut self, id: RecordingId, stage: Stage) {
        if let Ok(r) = self.recording_mut(id) {
            r.status = Status::Pending(stage);
            self.file.push_back(id);
        }
    }

    /// Stops the recording's processing if it is running, and removes it from the queue.
    fn remove_from_queue(&mut self, id: RecordingId) {
        if let Some(mut t) = self.processing.take_if(|t| t.recording == id) {
            t.job.stop();
        }
        self.file.retain(|x| *x != id);
    }

    // --- Time ----------------------------------------------------------------------------

    /// Moves `elapsed` seconds forward: the capture, the resource installation and the
    /// processing queue advance. Only one recording is processed at a time; during a capture, no
    /// stage starts (the one running goes to the end).
    pub fn advance(&mut self, elapsed: f64) -> Vec<Event> {
        let mut ev = Vec::new();
        if let Some(e) = &mut self.capture {
            let state = self.adapters.capture.poll(elapsed);
            e.duration = state.duration;
            e.levels = state.levels;
            if let Some(message) = state.error
                && let Some(e) = self.capture.take()
            {
                // Finish the file with what was captured.
                let duration = self.adapters.capture.stop().ok();
                self.keep_interrupted_capture(&e, duration, message, &mut ev);
            }
        }
        if let Some(t) = &mut self.installation {
            match t.poll(elapsed) {
                TaskProgress::Running(_) => {}
                TaskProgress::Done(()) => {
                    self.installation = None;
                    ev.push(Event::ResourcesInstalled);
                }
                TaskProgress::Failed(m) => {
                    self.installation = None;
                    ev.push(Event::InstallationFailed(m));
                }
            }
        }
        if let Some(t) = &mut self.verification
            && !matches!(t.poll(elapsed), TaskProgress::Running(_))
        {
            self.verification = None;
        }
        self.resources = self.adapters.resources.state();
        self.advance_trims(elapsed, &mut ev);
        if self.processing.is_none()
            && self.capture.is_none()
            && let Some(id) = self.file.pop_front()
            && let Some(Status::Pending(stage)) = self.recording(id).map(|r| r.status.clone())
        {
            self.start_stage(id, stage, &mut ev);
        }
        self.advance_processing(elapsed, &mut ev);
        // A stage done, a capture stopped: recordings have changed.
        if !ev.is_empty() {
            self.indexer();
        }
        ev
    }

    fn start_stage(&mut self, id: RecordingId, stage: Stage, ev: &mut Vec<Event>) {
        // Before the adapters get the files: they keep their names during the stage.
        self.convert_unless_in_use(id, false);
        match self.prepare(id, stage) {
            Ok(job) => {
                if let Ok(r) = self.recording_mut(id) {
                    r.status = Status::Running { stage, progress: 0.0 };
                }
                self.processing = Some(Processing { recording: id, job });
                self.persist(id, ev);
            }
            Err(message) => self.failure(id, stage, message, ev),
        }
    }

    fn prepare(&mut self, id: RecordingId, stage: Stage) -> Result<Job, String> {
        let r = self.recording(id).ok_or("enregistrement inconnu")?.clone();
        let audio = self.folder.on_disk(&r.folder_name, Role::Media);
        let a = &mut self.adapters;
        self.resources = a.resources.state();
        let missing: Vec<&str> = self.resources.iter().filter(|x| x.stages.contains(&stage) && x.state != ResourceState::Ready).map(|x| x.name.as_str()).collect();
        if !missing.is_empty() {
            return Err(format!("Ressources manquantes : {}.", missing.join(", ")));
        }
        Ok(match stage {
            Stage::Transcription => {
                let vocabulary = self.settings.lexicon.as_ref().and_then(|l| std::fs::read_to_string(l).ok()).map(|md| lexicon::vocabulary(&md)).unwrap_or_default();
                let words = a.transcriber.transcribe(TranscriptionRequest { audio: audio.clone(), duration: r.duration, vocabulary });
                let turns = a.diarizer.diarize(DiarizationRequest { audio, duration: r.duration, speaker_count: r.speaker_count });
                Job::Transcription { words: Part::Running(words), turns: Part::Running(turns) }
            }
            Stage::Review => {
                let lexicon = self.settings.lexicon.as_ref().and_then(|l| std::fs::read_to_string(l).ok()).unwrap_or_default();
                let request = ReviewRequest {
                    media: audio,
                    recordings_folder: self.folder.root().to_path_buf(),
                    folder_name: r.folder_name.clone(),
                    title: r.title.clone(),
                    start: r.start,
                    speaker_count: r.speaker_count,
                    // A redone review starts again from the raw transcription.
                    utterances: for_agent(&r, if r.raw.is_empty() { &r.utterances } else { &r.raw }),
                    vocabulary: lexicon::vocabulary(&lexicon),
                    lexicon,
                };
                Job::Review(Part::Running(a.agent.review(request)))
            }
            Stage::Summary => {
                self.folder.create(&r.folder_name)?;
                let request = SummaryRequest {
                    recordings_folder: self.folder.root().to_path_buf(),
                    context_folders: self.settings.context_folders.clone(),
                    summary_file: self.folder.file(&r.folder_name, Role::Summary),
                    sheet: self.folder.on_disk(&r.folder_name, Role::Sheet),
                    transcription: self.folder.file(&r.folder_name, Role::ReadableTranscription),
                    title: r.title.clone(),
                    start: r.start,
                    duration: r.duration,
                    utterances: for_agent(&r, &r.utterances),
                    speakers: r
                        .speakers
                        .iter()
                        .map(|l| AgentSpeaker {
                            label: l.label.clone(),
                            // A merged speaker's own name stays out of sight until split.
                            name: l.name.clone().filter(|_| l.merged_into.is_none()),
                            proposal: l.proposal.clone(),
                            justification: l.justification.clone(),
                            proposed_same_voice: l.suggested_merge.map(|j| r.speakers[j].label.clone()),
                            merged_into: l.merged_into.map(|j| r.speakers[r.displayed_speaker(j)].label.clone()),
                        })
                        .collect(),
                    markers: r.markers.clone(),
                    current_summary: (!r.summary.is_empty()).then(|| r.summary.clone()),
                };
                Job::Summary { result: Part::Running(a.agent.summarize(request)) }
            }
        })
    }

    fn advance_processing(&mut self, elapsed: f64, ev: &mut Vec<Event>) {
        let Some(t) = &mut self.processing else { return };
        let (id, stage) = (t.recording, t.job.stage());
        let issue = |p: Result<f64, String>, on_done: bool| match p {
            Err(e) => TaskProgress::Failed(e),
            Ok(_) if on_done => TaskProgress::Done(()),
            Ok(x) => TaskProgress::Running(x),
        };
        let issue = match &mut t.job {
            // Both halves run at the same time: the stage advances as fast as the slower one.
            Job::Transcription { words, turns } => match (words.poll(elapsed), turns.poll(elapsed)) {
                (Ok(a), Ok(b)) => issue(Ok(a.min(b)), words.on_done() && turns.on_done()),
                (Err(e), _) | (_, Err(e)) => TaskProgress::Failed(e),
            },
            Job::Review(p) => {
                let a = p.poll(elapsed);
                issue(a, p.on_done())
            }
            Job::Summary { result, .. } => {
                let a = result.poll(elapsed);
                issue(a, result.on_done())
            }
        };
        match issue {
            TaskProgress::Running(p) => {
                if let Ok(r) = self.recording_mut(id) {
                    r.status = Status::Running { stage, progress: p };
                }
            }
            TaskProgress::Failed(message) => {
                if let Some(mut t) = self.processing.take() {
                    t.job.stop();
                }
                self.failure(id, stage, message, ev);
            }
            TaskProgress::Done(()) => {
                let Some(t) = self.processing.take() else { return };
                let produced = match t.job {
                    Job::Transcription { words, turns } => StageOutput::Transcription(words.take().unwrap_or_default(), turns.take().unwrap_or_default()),
                    Job::Review(p) => StageOutput::Review(p.take().unwrap_or_default()),
                    Job::Summary { result } => match result.take() {
                        Some(r) => StageOutput::Summary(r),
                        None => return,
                    },
                };
                self.apply(id, stage, produced, ev);
            }
        }
    }

    /// Applies the output of a finished stage, then starts the next one (or makes it pending
    /// during a capture).
    fn apply(&mut self, id: RecordingId, stage: Stage, produced: StageOutput, ev: &mut Vec<Event>) {
        // The agent's session is kept even if its summary is rejected: it can be resumed.
        if let StageOutput::Summary(result) = &produced
            && let Ok(r) = self.recording_mut(id)
        {
            r.agent_sessions.summary = result.session.clone();
        }
        let name = self.recording(id).map(|r| r.folder_name.clone()).unwrap_or_default();
        let contents = match &produced {
            StageOutput::Summary(..) => match self.folder.read_summary(&name) {
                Ok(md) => Some(md),
                Err(e) => return self.failure(id, stage, format!("L'agent n'a pas écrit le bilan ({e})."), ev),
            },
            _ => None,
        };
        if let Some(missing) = contents.as_deref().and_then(summary::missing_parts) {
            return self.failure(id, stage, missing, ev);
        }
        // The summary was just written by the agent for Greffier: it is not a change made
        // outside the app.
        if contents.is_some()
            && let Some(name) = self.recording(id).map(|r| r.folder_name.clone())
        {
            self.note_end(&name, &[Role::Summary]);
        }
        let added = match &produced {
            StageOutput::Review(result) => self.enrich_lexicon(id, &result.lexicon_additions, ev),
            _ => Vec::new(),
        };
        let capturing = self.capture.is_some();
        let Ok(r) = self.recording_mut(id) else { return };
        match produced {
            StageOutput::Transcription(words, turns) => {
                let a = attribution::attribute(attribution::without_noises(words), turns);
                r.words = a.words;
                r.turns = a.turns;
                r.speakers = a.speakers;
                r.utterances = a.utterances;
                r.passages.clear();
                r.corrections = 0;
                r.raw.clear();
                r.review = None;
                r.manual_corrections.clear();
            }
            StageOutput::Review(result) => apply_review(r, result, added),
            StageOutput::Summary(result) => {
                r.set_summary(contents.unwrap_or_default());
                r.title = result.title;
                r.brief = result.brief;
                r.key_actions = result.actions.into_iter().take(3).collect();
                for p in result.speakers {
                    let index = |label: &str| r.speakers.iter().position(|l| l.label == label);
                    let Some(i) = index(&p.speaker) else { continue };
                    let same = p.same_voice_as.as_deref().and_then(index).filter(|j| r.displayed_speaker(*j) != r.displayed_speaker(i));
                    let l = &mut r.speakers[i];
                    // An empty name: the agent could not tell who it is, its justification says why.
                    l.proposal = Some(p.proposed_name).filter(|n| !n.trim().is_empty());
                    l.justification = p.justification;
                    l.suggested_merge = same;
                }
            }
        }
        r.completed_stage = Some(stage);
        ev.push(Event::StageDone { recording: id, stage });
        match stage.next() {
            None => {
                r.status = Status::Done;
                r.is_new = true;
                ev.push(Event::SummaryReady { recording: id, title: r.title.clone() });
                self.rename_from_title(id, ev);
            }
            Some(next) if capturing => {
                r.status = Status::Pending(next);
                self.file.push_front(id);
                self.persist(id, ev);
            }
            Some(next) => self.start_stage(id, next, ev),
        }
    }

    /// Writes to the lexicon the errors learned by the review that it does not know yet;
    /// returns those that were written. Without a lexicon, nothing is written.
    fn enrich_lexicon(&mut self, id: RecordingId, additions: &[LexiconAddition], ev: &mut Vec<Event>) -> Vec<LexiconAddition> {
        let Some(path) = self.settings.lexicon.clone() else { return Vec::new() };
        if additions.is_empty() {
            return Vec::new();
        }
        let md = std::fs::read_to_string(&path).unwrap_or_default();
        let (md, added) = lexicon::add_errors(&md, additions);
        if added.is_empty() {
            return added;
        }
        match lexicon::write(&path, &md) {
            Ok(()) => added,
            Err(e) => {
                ev.push(Event::WriteFailed { recording: id, message: format!("{} : {e}", path.display()) });
                Vec::new()
            }
        }
    }

    fn failure(&mut self, id: RecordingId, stage: Stage, message: String, ev: &mut Vec<Event>) {
        if let Ok(r) = self.recording_mut(id) {
            r.status = Status::Failed { stage, message: message.clone() };
        }
        ev.push(Event::StageFailed { recording: id, stage, message });
        self.persist(id, ev);
    }
}

/// The recording of a capture: its folder, its start, its markers and its speaker count.
/// Duration and markers to the hundredth of a second, as in the sheet.
fn captured_recording(id: RecordingId, e: &LiveCapture, duration: f64) -> Recording {
    let hundredth = |t: f64| (t * 100.0).round() / 100.0;
    let mut r = Recording::new(id, e.folder_name.clone(), e.start, hundredth(duration));
    r.speaker_count = e.speaker_count;
    r.markers = e.markers.iter().enumerate().map(|(i, t)| Marker { instant: hundredth(*t), label: format!("Repère {}", i + 1) }).collect();
    r
}

fn speaker_mut(r: &mut Recording, i: usize) -> Result<&mut Speaker, Rejection> {
    r.speakers.get_mut(i).ok_or(Rejection::Impossible(Reason::UnknownSpeaker))
}

/// The transcription cannot be corrected while a stage is about to redo it: the transcription
/// starts from scratch, the review reopens every passage to check.
fn transcription_editable(r: &Recording) -> Result<(), Rejection> {
    match r.status {
        Status::Running { stage, .. } | Status::Pending(stage) if stage <= Stage::Review => {
            impossible(Reason::TranscriptionBeingProcessed)
        }
        _ => Ok(()),
    }
}

/// Keeps the change to an utterance's text as a manual correction.
fn correct_utterance(r: &mut Recording, utterance: usize, text: String) -> Result<(), Rejection> {
    let text = text.trim();
    if text.is_empty() {
        return impossible(Reason::EmptyUtterance);
    }
    let Some(x) = r.utterances.get(utterance) else { return impossible(Reason::UnknownUtterance) };
    let Some((start, end, after)) = word_difference(&x.text, text) else { return Ok(()) };
    // The utterance's passages to check are resolved in their tab.
    for p in x.passages.iter().filter_map(|&i| r.passages.get(i)) {
        let shown = p.text(&p.status);
        if let Some(a) = x.text.find(shown)
            && start < a + shown.len()
            && a < end
        {
            return impossible(Reason::InPassageToCheck);
        }
    }
    let before = x.text[start..end].to_string();
    r.utterances[utterance].text = text.to_string();
    r.manual_corrections.push(ManualCorrection { utterance, before, after });
    Ok(())
}

/// What changes from `before` to `after`, widened to whole words: the byte range of `before`
/// and the text replacing it. `None` if they are identical.
fn word_difference(before: &str, after: &str) -> Option<(usize, usize, String)> {
    if before == after {
        return None;
    }
    // The common start, then the common end without overlapping the start.
    let mut start = before.char_indices().zip(after.chars()).find(|((_, a), b)| a != b).map_or(before.len().min(after.len()), |((i, _), _)| i);
    while !before.is_char_boundary(start) || !after.is_char_boundary(start) {
        start -= 1;
    }
    let mut common = 0;
    for (a, b) in before[start..].chars().rev().zip(after[start..].chars().rev()) {
        if a != b {
            break;
        }
        common += a.len_utf8();
    }
    let (mut end_before, mut end_after) = (before.len() - common, after.len() - common);
    // To whole words: the start moves back and the end forward (within the common part) up to a blank.
    while let Some(c) = before[..start].chars().next_back().filter(|c| !c.is_whitespace()) {
        start -= c.len_utf8();
    }
    while let Some(c) = before[end_before..].chars().next().filter(|c| !c.is_whitespace()) {
        end_before += c.len_utf8();
        end_after += c.len_utf8();
    }
    Some((start, end_before, after[start..end_after].to_string()))
}

/// Resolves a passage to check: the utterance's text goes from what the passage shows in it
/// (the excerpt, the hypothesis or the correction) to what the resolution puts there.
fn resolve(r: &mut Recording, passage: usize, resolution: Resolution) -> Result<(), Rejection> {
    let Some(p) = r.passages.get(passage) else { return impossible(Reason::UnknownPassage) };
    let status = match resolution {
        Resolution::AcceptHypothesis if p.hypothesis.is_none() => return impossible(Reason::NoHypothesis),
        Resolution::AcceptHypothesis => PassageStatus::HypothesisAccepted,
        Resolution::KeepOriginal => PassageStatus::OriginalKept,
        Resolution::Correct(text) if text.trim().is_empty() => return impossible(Reason::EmptyCorrection),
        Resolution::Correct(text) => PassageStatus::CorrectedManually(text.trim().to_string()),
        Resolution::Reopen => PassageStatus::Pending,
    };
    let (current, new) = (p.text(&p.status).to_string(), p.text(&status).to_string());
    let utterance = p.utterance;
    let Some(x) = r.utterances.get_mut(utterance) else { return impossible(Reason::UnknownUtterance) };
    if current != new && !replace(&mut x.text, &current, &new) {
        return impossible(Reason::CorrectedByHand(current));
    }
    r.passages[passage].status = status;
    Ok(())
}

/// Replaces the first occurrence of `before` with `after`; returns `false` if `before` is empty
/// or absent.
fn replace(text: &mut String, before: &str, after: &str) -> bool {
    match text.find(before).filter(|_| !before.is_empty()) {
        Some(i) => {
            text.replace_range(i..i + before.len(), after);
            true
        }
        None => false,
    }
}

/// A hypothesis that is not one (empty, "?", "? (peut-être…)") is not kept.
fn hypothesis(h: Option<String>) -> Option<String> {
    h.map(|h| h.trim().to_string()).filter(|h| !h.is_empty() && !h.starts_with('?'))
}

/// Applies the review result, always from the raw transcription (a redone review does not
/// stack on the previous one). What does not apply (unknown utterance or speaker, missing
/// text) is discarded and does not go into the log. `added`: the errors actually written to
/// the lexicon.
fn apply_review(r: &mut Recording, result: ReviewResult, added: Vec<LexiconAddition>) {
    if r.raw.is_empty() {
        r.raw = r.utterances.iter().map(|x| Utterance { passages: vec![], ..x.clone() }).collect();
    }
    r.utterances = r.raw.clone();
    let mut log = ReviewLog { lexicon_additions: added, ..Default::default() };
    for c in result.corrections {
        let Some(x) = r.utterances.get_mut(c.utterance) else { continue };
        if c.before != c.after && replace(&mut x.text, &c.before, &c.after) {
            log.corrections.push(c);
        }
    }
    for c in result.speaker_changes {
        let Some(i) = r.speakers.iter().position(|l| l.label == c.speaker) else { continue };
        let Some(x) = r.utterances.get(c.utterance) else { continue };
        if r.displayed_speaker(x.speaker) == r.displayed_speaker(i) {
            continue;
        }
        r.utterances[c.utterance].speaker = i;
        log.speaker_changes.push(c);
    }
    let mut to_check = Vec::new();
    for p in result.corrected_passages {
        let Some(x) = r.utterances.get_mut(p.utterance) else { continue };
        let after = p.after.trim();
        if after.is_empty() || after.starts_with('?') || after == p.excerpt.trim() {
            continue;
        }
        if replace(&mut x.text, &p.excerpt, after) {
            log.corrected_passages.push(CorrectedPassage { after: after.to_string(), ..p });
        } else {
            // The excerpt is no longer in the utterance (a sure correction touched it): to check.
            to_check.push(FlaggedPassage { utterance: p.utterance, excerpt: p.excerpt, hypothesis: Some(after.to_string()), relisten: p.relisten });
        }
    }
    r.corrections = (log.corrections.len() + log.corrected_passages.len()) as u32;
    r.passages.clear();
    for p in result.passages_to_check.into_iter().chain(to_check) {
        let Some(x) = r.utterances.get_mut(p.utterance) else { continue };
        // Each flagged passage counts, even several in one utterance; the same one twice
        // counts as one.
        if p.excerpt.trim().is_empty() || x.passages.iter().any(|&i| r.passages[i].excerpt == p.excerpt) {
            continue;
        }
        x.passages.push(r.passages.len());
        r.passages.push(PassageToCheck { utterance: p.utterance, excerpt: p.excerpt, hypothesis: hypothesis(p.hypothesis), relisten: p.relisten, status: PassageStatus::Pending });
    }
    // Manual corrections made on the previous review are reapplied if their text is still
    // there.
    let manual = std::mem::take(&mut r.manual_corrections);
    for c in manual {
        if let Some(x) = r.utterances.get_mut(c.utterance)
            && replace(&mut x.text, &c.before, &c.after)
        {
            r.manual_corrections.push(c);
        }
    }
    r.agent_sessions.review = result.session;
    r.review = Some(log);
}

fn for_agent(r: &Recording, utterances: &[Utterance]) -> Vec<AgentUtterance> {
    utterances
        .iter()
        .enumerate()
        .map(|(number, x)| {
            let l = &r.speakers[r.displayed_speaker(x.speaker)];
            AgentUtterance { number, speaker: l.label.clone(), name: l.name.clone(), start: x.start, end: x.end, text: x.text.clone() }
        })
        .collect()
}
