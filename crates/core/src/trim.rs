//! Trimming a media (glossary: Trim): finding where the meeting ended on the Mac-audio
//! track, and cutting off what follows.
//!
//! [`meeting_end`] reads the level of the "Mac audio only" track (the other participants): the
//! meeting is the last long burst of activity there, with the bursts that follow it closely
//! enough (a goodbye, the leave chime, a short wrap-up after a break), and then a long silence. A
//! short sound far into that silence (a notification hours later, a system sound, a short clip)
//! is not the meeting: it neither ends it nor breaks the silence after it.
//!
//! The microphone track speaks for the user. Their speech counts with the others' in a wrap-up
//! after a break; their speech right after the others' last word (the user's closing words)
//! extends the end; speech that goes on too long after it, or a lot of it later, means the
//! meeting may go on in the room: no end is proposed. Speech is told from the room and the
//! keyboard by the user's own voice, as the microphone heard it during the meeting: loud enough
//! compared with it, and dense over a phrase, where typing is spiky (see [`EndDetection`] and ADR
//! 0007 for the values and their limits). Cutting meeting content is
//! much worse than keeping a few minutes too many, which the user can trim by hand: in doubt,
//! a later end or none.

/// The parameters of [`meeting_end`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EndDetection {
    /// A Mac-audio window louder than this, in dBFS, is active. The Mac audio falls to digital
    /// silence (about −120 dBFS) once the call is over.
    pub threshold: f32,
    /// The silence that must follow the meeting, in seconds.
    pub min_silence: f64,
    /// Sounds less than this apart, in seconds, belong to the same burst of activity: the pauses
    /// of a conversation.
    pub max_gap: f64,
    /// A burst is surely the meeting once its active windows add up to this, in seconds: more
    /// than any notification, system sound or short clip, less than a few minutes of call.
    pub min_active: f64,
    /// Any burst starting less than this after the meeting's last sound, in seconds, still
    /// belongs to the meeting and extends it (the leave chime, a « salut »), link by link.
    pub attach_gap: f64,
    /// A burst holding at least [`EndDetection::voice_active`] of activity belongs to the meeting
    /// up to this far after its last sound, in seconds: a goodbye from the others after minutes
    /// where only the user spoke (the Mac audio is then quiet). A burst's activity is the
    /// others' and the user's speech within [`EndDetection::max_gap`] of it, together.
    pub voice_attach_gap: f64,
    /// The activity, in seconds, that tells a few words (a goodbye) from a notification, which
    /// lasts a second or two.
    pub voice_active: f64,
    /// A burst holding at least [`EndDetection::wrap_up_active`] of activity belongs to the
    /// meeting up to this far after its last sound, in seconds: a short wrap-up after a break.
    pub wrap_up_gap: f64,
    /// The activity, in seconds, of a wrap-up: more than a notification or a system sound (1 to
    /// 3 s), less than half a minute of conversation (about three quarters active). A ring of 20
    /// to 30 s holds more: it moves the end later.
    pub wrap_up_active: f64,
    /// Kept after the meeting's last sound, in seconds, so the last words are not cut.
    pub margin: f64,
    /// An end that would keep less than this, in seconds, is not proposed: too little to be sure
    /// it was the meeting, and trimming there would throw almost everything away.
    pub min_kept: f64,
    /// A microphone window below this, in dBFS, is digital silence (a microphone not in use, a
    /// headset taking over): it is neither the room nor the voice.
    pub digital_silence: f32,
    /// A microphone window is speech only this far above the microphone's noise floor at least,
    /// in dB: above the room's own ups and downs, and colleagues talking a few metres away.
    pub microphone_rise: f32,
    /// A microphone window is speech when it comes within this many dB of the user's voice (the
    /// middle level of their speech during the meeting): closing words said leaning back, 8 to 10
    /// dB softer, still count.
    pub voice_margin: f32,
    /// Microphone sounds less than this apart, in seconds, make one phrase: the pauses between
    /// words.
    pub microphone_pause: f64,
    /// A phrase is speech only if it holds this much activity, in seconds (a word or more; a key
    /// or a click holds less)...
    pub microphone_phrase: f64,
    /// ...and if its sounds of two windows or more (0.2 s, a syllable) fill at least this share
    /// of it: speech is dense and continuous over a phrase (54 to 87 % on three real meetings).
    /// It keeps out isolated sounds (clicks, a key now and then), not typing: a key's press and
    /// release, about 100 ms apart, fill two windows in a row, and real typing reaches 48 to 85
    /// % (ADR 0007, a known limit). Typing is told from speech by its level alone, below the
    /// voice ([`EndDetection::voice_margin`]).
    pub microphone_density: f64,
    /// Phrases less than this apart, in seconds, are one stretch of speech: the pauses between
    /// sentences (1.2 to 2.5 s).
    pub speech_pause: f64,
    /// Any stretch of speech (a phrase or more: a goodbye, a last sentence) starting less than
    /// this after the end, in seconds, extends it. Kept short: a few keys taken for a word now
    /// and then, an hour long, must not chain.
    pub goodbye_gap: f64,
    /// A stretch of speech holding this much activity, in seconds, extends the end up to
    /// [`EndDetection::closing_gap`] after it, counts towards [`EndDetection::microphone_guard`],
    /// and measures the user's voice during the meeting: a few sentences.
    pub microphone_sustained: f64,
    /// The user's speech ([`EndDetection::microphone_sustained`]) starting less than this after
    /// the meeting's end, in seconds, extends it, link by link: the user's closing words, as
    /// [`EndDetection::attach_gap`] for the others.
    pub closing_gap: f64,
    /// The user's closing words end at most this long after the others' last sound, in seconds;
    /// speech going on further means the meeting may go on in the room: no end is proposed.
    pub closing_reach: f64,
    /// When the part that would be cut holds this much of the user's speech, in seconds, within
    /// any [`EndDetection::microphone_span`], the meeting may go on in the room (an in-person
    /// meeting, a talk after the call): no end is proposed.
    pub microphone_guard: f64,
    /// The stretch, in seconds, over which [`EndDetection::microphone_guard`] is counted:
    /// speech is continuous, the bits of the keyboard taken for it are scattered over hours.
    pub microphone_span: f64,
}

impl Default for EndDetection {
    fn default() -> EndDetection {
        EndDetection {
            threshold: -50.0,
            min_silence: 300.0,
            max_gap: 45.0,
            min_active: 30.0,
            attach_gap: 120.0,
            voice_attach_gap: 240.0,
            voice_active: 5.0,
            wrap_up_gap: 600.0,
            wrap_up_active: 12.0,
            margin: 5.0,
            min_kept: 60.0,
            digital_silence: -100.0,
            microphone_rise: 8.0,
            voice_margin: 18.0,
            microphone_pause: 1.0,
            microphone_phrase: 0.5,
            microphone_density: 0.35,
            speech_pause: 2.5,
            goodbye_gap: 15.0,
            microphone_sustained: 4.0,
            closing_gap: 120.0,
            closing_reach: 240.0,
            microphone_guard: 90.0,
            microphone_span: 300.0,
        }
    }
}

/// The level windows the energy extraction gives, in seconds.
pub const LEVEL_WINDOW: f64 = 0.1;

/// A burst of activity: its first and last active windows, and how many windows of it are active.
#[derive(Clone, Copy, Debug)]
struct Burst {
    first: usize,
    last: usize,
    active: usize,
}

/// The bursts of the windows `active` says are active, sounds at most `max_gap` windows apart
/// making one burst.
fn bursts(n: usize, active: impl Fn(usize) -> bool, max_gap: usize) -> Vec<Burst> {
    let mut out: Vec<Burst> = Vec::new();
    for i in (0..n).filter(|&i| active(i)) {
        match out.last_mut() {
            Some(b) if i - b.last <= max_gap => {
                b.last = i;
                b.active += 1;
            }
            _ => out.push(Burst { first: i, last: i, active: 1 }),
        }
    }
    out
}

/// Where the meeting ended, in seconds from the start of the media, from the levels of the
/// Mac-audio track and of the microphone track (one level in dBFS per `window` seconds; the
/// microphone's may be empty, without such a track).
///
/// The others' part of the meeting is the last burst of the Mac audio that is surely the meeting
/// ([`EndDetection::min_active`]), with the bursts that follow it closely enough
/// ([`EndDetection::attach_gap`], [`EndDetection::voice_attach_gap`],
/// [`EndDetection::wrap_up_gap`]), the user's speech around them counting with them. The user's
/// speech that follows it closely extends it ([`EndDetection::goodbye_gap`],
/// [`EndDetection::closing_gap`]). The end is the last sound plus the margin, if at least
/// [`EndDetection::min_silence`] follows it, sounds farther away aside.
///
/// `None` when the meeting goes on to the end, when the silence after it is too short, when no
/// burst is surely the meeting (an in-person meeting, with a silent Mac audio), when the end would
/// keep less than [`EndDetection::min_kept`], or when the user is heard speaking too long after
/// the others ([`EndDetection::closing_reach`]) or too much in the part that would go
/// ([`EndDetection::microphone_guard`]).
pub fn meeting_end(mac_audio: &[f32], microphone: &[f32], window: f64, params: &EndDetection) -> Option<f64> {
    find_end(mac_audio, microphone, window, params).map(|found| found.end)
}

/// Where the meeting ended, and what says so (see [`find_end`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EndFound {
    /// The proposed end, in seconds from the start of the media: the last sound, plus the
    /// margin.
    pub end: f64,
    /// When the others' last sound ends (the Mac audio), in seconds.
    pub others: f64,
    /// When the user's closing words end, in seconds, if they go on after the others.
    pub closing: Option<f64>,
}

/// [`meeting_end`], with when the others fell silent and until when the user concluded.
pub fn find_end(mac_audio: &[f32], microphone: &[f32], window: f64, params: &EndDetection) -> Option<EndFound> {
    if mac_audio.is_empty() || window <= 0.0 {
        return None;
    }
    let windows = |seconds: f64| (seconds / window).round() as usize;
    let total = mac_audio.len() as f64 * window;
    let all = bursts(mac_audio.len(), |i| mac_audio[i] > params.threshold, windows(params.max_gap));
    let anchor = all.iter().rposition(|b| b.active >= windows(params.min_active).max(1))?;
    let speech = Speech::of(microphone, all[anchor].last + 1, params, window);
    let mut last = all[anchor].last;
    for b in &all[anchor + 1..] {
        let gap = b.first - last;
        // The others' activity, with the user's speech around it (a wrap-up where the user does
        // most of the talking).
        let around = b.first.saturating_sub(windows(params.max_gap)).max(last + 1)..=(b.last + windows(params.max_gap)).min(mac_audio.len() - 1);
        let active = around.filter(|&i| mac_audio[i] > params.threshold || speech.voiced(i)).count();
        let reaches = |gap_s: f64, active_s: f64| gap <= windows(gap_s) && active >= windows(active_s);
        if reaches(params.attach_gap, 0.0) || reaches(params.voice_attach_gap, params.voice_active) || reaches(params.wrap_up_gap, params.wrap_up_active) {
            last = b.last;
        } else {
            // The bursts after it are farther still: noise in the silence.
            break;
        }
    }
    // The user's closing words.
    let others_end = last;
    for s in &speech.stretches {
        if s.first > last + windows(params.closing_gap) {
            break;
        }
        let gap = if s.active >= windows(params.microphone_sustained) { params.closing_gap } else { params.goodbye_gap };
        if s.last <= last || s.first > last + windows(gap) {
            continue;
        }
        last = s.last;
        if last - others_end > windows(params.closing_reach) {
            return None;
        }
    }
    let end = (last + 1) as f64 * window;
    let proposed = (end + params.margin).min(total);
    if total - end < params.min_silence || proposed < params.min_kept {
        return None;
    }
    let guarded = speech.most_within(windows(proposed), windows(params.microphone_span), windows(params.microphone_sustained));
    let at = |w: usize| (w + 1) as f64 * window;
    (guarded < windows(params.microphone_guard)).then_some(EndFound { end: proposed, others: at(others_end), closing: (last > others_end).then(|| at(last)) })
}

/// The user's speech on the microphone track.
struct Speech {
    /// Whether each microphone window is the user's voice: loud enough, in a phrase.
    voiced: Vec<bool>,
    /// The stretches of speech, in order: phrases with the pauses between sentences; their
    /// activity counts their voiced windows.
    stretches: Vec<Burst>,
}

impl Speech {
    /// The speech in these microphone levels, the user's voice measured on the first `meeting`
    /// windows (the meeting, as the Mac audio gives it).
    ///
    /// The noise floor is the level the microphone stays above nine tenths of the time, digital
    /// silence aside. The user's voice is the middle level of the speech the microphone heard
    /// during the meeting, louder than [`EndDetection::microphone_rise`] over the floor. A window
    /// is active within [`EndDetection::voice_margin`] of the voice and that far over the floor
    /// at least; the phrases of active windows ([`EndDetection::microphone_pause`]) that hold a
    /// word ([`EndDetection::microphone_phrase`]) and are dense
    /// ([`EndDetection::microphone_density`]) are speech, and make stretches with the pauses
    /// between sentences ([`EndDetection::speech_pause`]).
    fn of(microphone: &[f32], meeting: usize, params: &EndDetection, window: f64) -> Speech {
        let heard = microphone.iter().copied().filter(|&l| l >= params.digital_silence).collect();
        let Some(floor) = percentile(heard, 0.10) else { return Speech { voiced: Vec::new(), stretches: Vec::new() } };
        let lowest = floor + params.microphone_rise;
        // The middle of the voice, not its loud end: a door or a laugh close to the microphone
        // is louder than the voice, not as frequent.
        let meeting_part = &microphone[..meeting.min(microphone.len())];
        let during = Speech::at(meeting_part, lowest, params, window);
        let sustained = (params.microphone_sustained / window).round() as usize;
        let levels: Vec<f32> = during.lasting(sustained).flat_map(|s| (s.first..=s.last).filter(|&i| during.voiced[i]).map(|i| meeting_part[i])).collect();
        let voice = if levels.len() >= sustained { percentile(levels, 0.5) } else { None };
        Speech::at(microphone, voice.map_or(lowest, |v| lowest.max(v - params.voice_margin)), params, window)
    }

    /// The speech in these levels, a window being active at `level` or louder.
    fn at(levels: &[f32], level: f32, params: &EndDetection, window: f64) -> Speech {
        let windows = |seconds: f64| (seconds / window).round() as usize;
        let active = |i: usize| levels[i] >= level;
        // A window in a sound of two windows or more: a keystroke is mostly alone.
        let lasting = |i: usize| active(i) && ((i > 0 && active(i - 1)) || (i + 1 < levels.len() && active(i + 1)));
        let dense = |b: &Burst| (b.first..=b.last).filter(|&i| lasting(i)).count() as f64 >= params.microphone_density * (b.last - b.first + 1) as f64;
        let phrases = bursts(levels.len(), active, windows(params.microphone_pause)).into_iter().filter(|b| b.active >= windows(params.microphone_phrase) && dense(b));
        let mut voiced = vec![false; levels.len()];
        let mut stretches: Vec<Burst> = Vec::new();
        for p in phrases {
            (p.first..=p.last).for_each(|i| voiced[i] = active(i));
            match stretches.last_mut() {
                Some(s) if p.first - s.last <= windows(params.speech_pause) => {
                    s.last = p.last;
                    s.active += p.active;
                }
                _ => stretches.push(p),
            }
        }
        Speech { voiced, stretches }
    }

    /// Whether the microphone window `i` is the user's voice.
    fn voiced(&self, i: usize) -> bool {
        self.voiced.get(i).copied().unwrap_or(false)
    }

    /// The stretches holding at least `active` windows of speech.
    fn lasting(&self, active: usize) -> impl Iterator<Item = &Burst> {
        self.stretches.iter().filter(move |s| s.active >= active)
    }

    /// The most speech, in windows, within any `span` windows from window `from` on, counting the
    /// stretches holding at least `sustained` windows.
    fn most_within(&self, from: usize, span: usize, sustained: usize) -> usize {
        let parts: Vec<(usize, usize, usize)> = self.lasting(sustained).filter(|b| b.last >= from).map(|b| (b.first.max(from), b.last, b.active)).collect();
        // A stretch starting at each burst's start holds the most there is from it on.
        (0..parts.len())
            .map(|i| {
                let until = parts[i].0 + span;
                parts[i..].iter().take_while(|p| p.0 < until).map(|&(first, last, active)| {
                    // A burst running past the stretch counts for its share inside it.
                    let length = last - first + 1;
                    let inside = (until.min(last + 1) - first).min(length);
                    active * inside / length
                }).sum()
            })
            .max()
            .unwrap_or(0)
    }
}

/// The value `levels` stay above a `share` of the time; `None` without levels.
fn percentile(mut levels: Vec<f32>, share: f64) -> Option<f32> {
    if levels.is_empty() {
        return None;
    }
    levels.sort_by(f32::total_cmp);
    Some(levels[((levels.len() as f64 * share) as usize).min(levels.len() - 1)])
}

// --- The trim proposal, before processing --------------------------------------------------------

use std::path::{Path, PathBuf};

use crate::adapters::{BoxedTask, LevelsRequest, TaskProgress, RecordingLevels, TrimRequest};
use crate::folder::{RecordingsFolder, Role, mp4};
use crate::{Event, Greffier, RecordingId, Operation, Reason, Rejection, Stage, Status};

/// The meeting's end is looked for on its own (a capture that stops, an import) only in
/// media long enough to hold the silence that follows it and a few minutes of recording
/// before it, in seconds. Asked by hand ([`crate::Command::FindEnd`]), it is looked for in any.
pub const MIN_ANALYZED_DURATION: f64 = 360.0;

/// The shortest part a trim keeps, in seconds.
pub const MIN_KEPT: f64 = 1.0;

/// The hidden folder, in the recording's folder, where a trim writes the trimmed copy and sets the
/// original aside during the swap. Nothing else uses it; what an interrupted trim leaves there
/// is cleaned up at the next launch ([`RecordingsFolder::recover_trim`]).
pub const STAGING_FOLDER: &str = ".greffier-recadrage";

/// The trimmed copy being written, in the staging folder.
const TRIMMED_COPY: &str = "recadrage.mp4";

/// How far the trimmed media's duration may stray from the part asked for, in seconds: the
/// export starts the picture on a key frame (every 2 s in a media captured by Greffier).
const DURATION_TOLERANCE: f64 = 2.5;

/// Where a recording's trim stands (see [`Greffier::trim`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TrimState {
    /// The Mac-audio track is being read to find where the meeting ended.
    Analyzing,
    /// The meeting's end, found: it waits for the user to trim ([`crate::Command::Trim`]) or to
    /// decline ([`crate::Command::DeclineTrim`]). `others` is when the others' last sound ends,
    /// `closing` when the user's closing words end, if they go on after it (in seconds).
    Proposed { end: f64, others: f64, closing: Option<f64> },
    /// Asked by hand, the search found no end (or could not read the Mac audio): the user places
    /// it on the timeline and trims, or cancels.
    NotFound,
    /// The trimmed media is being written: the part between `start` and `end` is kept.
    Trimming { start: f64, end: f64 },
}

enum Step {
    Analyzing(BoxedTask<Option<RecordingLevels>>),
    Proposed(EndFound),
    NotFound,
    /// `media`: the original, where it was when the trim started.
    Trimming { task: BoxedTask<()>, start: f64, end: f64, media: PathBuf, temporary: PathBuf },
}

/// Where a pending trim comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrimOrigin {
    /// A long capture stopped: its end was looked for on its own.
    Stopped,
    /// A medium was imported: its end was looked for on its own; the now-or-later question
    /// follows.
    Imported,
    /// The user asked to trim (« Recadrer… », [`crate::Command::FindEnd`]).
    Asked,
}

/// A recording not processed yet, held while its trim is pending.
pub(crate) struct PendingTrim {
    recording: RecordingId,
    step: Step,
    /// The share of the search, or of the trimmed copy, done, from 0 to 1.
    progress: f64,
    /// The proposed end, to come back to if the trim fails.
    proposal: Option<EndFound>,
    /// Asked by hand ([`TrimOrigin::Asked`]): without an end found, the user places it.
    origin: TrimOrigin,
    /// Queue the recording once the trim is settled: a capture that stops with
    /// [`crate::Settings::process_on_stop`].
    then_process: bool,
}

impl PendingTrim {
    fn state(&self) -> TrimState {
        match &self.step {
            Step::Analyzing(_) => TrimState::Analyzing,
            Step::Proposed(f) => TrimState::Proposed { end: f.end, others: f.others, closing: f.closing },
            Step::NotFound => TrimState::NotFound,
            Step::Trimming { start, end, .. } => TrimState::Trimming { start: *start, end: *end },
        }
    }

    /// Abandons the analysis or the trim running; a trimmed copy being written is removed.
    fn stop(&mut self) {
        match &mut self.step {
            Step::Analyzing(task) => task.stop(),
            Step::Trimming { task, temporary, .. } => {
                task.stop();
                remove_copy(temporary);
            }
            Step::Proposed(_) | Step::NotFound => {}
        }
    }

    /// Where the trim goes back to when the trimmed copy could not replace the original: the
    /// proposal, or placing the end by hand; `None` when nothing was pending before the trim.
    fn back(&self) -> Option<Step> {
        match self.proposal {
            Some(found) => Some(Step::Proposed(found)),
            None if self.origin == TrimOrigin::Asked => Some(Step::NotFound),
            None => None,
        }
    }
}

/// Removes a trimmed copy that will not be used, and its staging folder once empty.
fn remove_copy(temporary: &Path) {
    let _ = std::fs::remove_file(temporary);
    if let Some(staging) = temporary.parent() {
        let _ = std::fs::remove_dir(staging);
    }
}

/// Seconds to the hundredth, as in the sheet.
fn hundredth(t: f64) -> f64 {
    (t * 100.0).round() / 100.0
}

impl RecordingsFolder {
    /// The original media that a trim's swap set aside in recording `name`'s staging folder, if it
    /// is there, and its place: it keeps its name, which may be its old one (ADR 0008).
    pub(crate) fn trimmed_original(&self, name: &str) -> Option<(PathBuf, PathBuf)> {
        let staging = self.trim_staging(name);
        [self.file(name, Role::Media), self.old_media_file(name, "mp4")].into_iter().find_map(|media| {
            let original = staging.join(media.file_name()?);
            original.is_file().then_some((original, media))
        })
    }

    /// The staging folder of recording `name`'s trims.
    pub fn trim_staging(&self, name: &str) -> PathBuf {
        self.folder(name).join(STAGING_FOLDER)
    }

    /// Cleans up what an interrupted trim (the app quit or stopped dead) left in recording `name`'s
    /// folder. An original set aside during the swap goes back to its place, over a trimmed copy
    /// that may already be there: the sheet still describes the original, the trim never ended.
    /// A trimmed copy being written is removed. Returns whether a trim was interrupted there:
    /// the sheet may then not match the media on disk (the app stopped after the swap, before
    /// the sheet), see `Greffier::match_durations_to_media`.
    pub fn recover_trim(&self, name: &str) -> bool {
        let staging = self.trim_staging(name);
        if !staging.is_dir() {
            return false;
        }
        if let Some((original, media)) = self.trimmed_original(name) {
            let _ = std::fs::rename(&original, &media);
        }
        let _ = std::fs::remove_file(staging.join(TRIMMED_COPY));
        // Anything else left there is not Greffier's to delete: the folder stays then.
        let _ = std::fs::remove_dir(&staging);
        true
    }
}

impl Greffier {
    /// Where the recording's trim stands, while one is pending: its end being looked for,
    /// proposed, to place by hand, or the trimmed media being written. The recording is not
    /// processed meanwhile.
    pub fn trim(&self, id: RecordingId) -> Option<TrimState> {
        self.pending_trim(id).map(PendingTrim::state)
    }

    /// The share done, from 0 to 1, of the search for the meeting's end or of the trimmed copy,
    /// while one runs.
    pub fn trim_progress(&self, id: RecordingId) -> Option<f64> {
        self.pending_trim(id).filter(|t| matches!(t.step, Step::Analyzing(_) | Step::Trimming { .. })).map(|t| t.progress)
    }

    /// Whether the recording is queued once its pending trim is settled: a capture that stopped
    /// with [`crate::Settings::process_on_stop`]. Otherwise (an import, a trim asked by hand) it
    /// stays to process.
    pub fn trim_then_processes(&self, id: RecordingId) -> bool {
        self.pending_trim(id).is_some_and(|t| t.then_process)
    }

    /// Where the pending trim comes from: a capture that stopped, an import, or the user.
    pub fn trim_origin(&self, id: RecordingId) -> Option<TrimOrigin> {
        self.pending_trim(id).map(|t| t.origin)
    }

    fn pending_trim(&self, id: RecordingId) -> Option<&PendingTrim> {
        self.trims.iter().find(|t| t.recording == id)
    }

    /// A trim is running (analysis or trimmed copy): time must move.
    pub(crate) fn trims_running(&self) -> bool {
        self.trims.iter().any(|t| matches!(t.step, Step::Analyzing(_) | Step::Trimming { .. }))
    }

    /// Starts looking for the end of a meeting not processed yet (a capture that stops, an
    /// import), if its media is long enough. Returns whether it did: the recording is then held,
    /// and queued once the trim is settled if `then_process`.
    pub(crate) fn look_for_end(&mut self, id: RecordingId, origin: TrimOrigin, then_process: bool) -> bool {
        if self.recording(id).is_none_or(|r| r.duration < MIN_ANALYZED_DURATION) {
            return false;
        }
        self.start_search(id, origin, then_process).is_ok()
    }

    /// The user asks to trim a recording not processed yet ([`crate::Command::FindEnd`]): its end is
    /// looked for again, whatever the media's length; if none is found, the user places it.
    pub(crate) fn find_end(&mut self, id: RecordingId) -> Result<(), Rejection> {
        let r = self.recording(id).ok_or(Rejection::UnknownRecording(id))?;
        if r.status.in_queue() || r.status == Status::Capturing {
            return Err(Reason::BeingProcessed.into());
        }
        if self.trim(id).is_some() {
            return Err(Reason::TrimUnderWay.into());
        }
        self.start_search(id, TrimOrigin::Asked, false)
    }

    fn start_search(&mut self, id: RecordingId, origin: TrimOrigin, then_process: bool) -> Result<(), Rejection> {
        let r = self.recording(id).ok_or(Rejection::UnknownRecording(id))?;
        if r.completed_stage.is_some() {
            return Err(Reason::AlreadyTranscribed.into());
        }
        if self.trim(id).is_some() {
            return Err(Reason::TrimUnderWay.into());
        }
        let name = r.folder_name.clone();
        self.convert_unless_in_use(id, false);
        let Some(media) = self.folder.mp4_media(&name) else { return Err(Reason::NotTrimmable.into()) };
        let duration = self.recording(id).map_or(0.0, |r| r.duration);
        let task = self.adapters.audio_levels.mac_audio_levels(LevelsRequest { media, duration });
        self.trims.push(PendingTrim { recording: id, step: Step::Analyzing(task), progress: 0.0, proposal: None, origin, then_process });
        Ok(())
    }

    /// Abandons the recording's pending trim, if any (recording deleted, folder gone).
    pub(crate) fn forget_trim(&mut self, id: RecordingId) {
        if let Some(i) = self.trims.iter().position(|t| t.recording == id) {
            self.trims.remove(i).stop();
        }
    }

    /// Processing waits for the trim decision.
    pub(crate) fn check_no_pending_trim(&self, id: RecordingId) -> Result<(), Rejection> {
        let reason = match self.trim(id) {
            None => return Ok(()),
            Some(TrimState::Analyzing) => Reason::EndBeingSought,
            Some(TrimState::Proposed { .. }) => Reason::EndToConfirm,
            Some(TrimState::NotFound) => Reason::EndToPlace,
            Some(TrimState::Trimming { .. }) => Reason::BeingTrimmed,
        };
        Err(reason.into())
    }

    /// The user declines the proposal (or stops the search for the end, or cancels a trim asked
    /// by hand): the media stays whole and the recording goes on as it would have.
    pub(crate) fn decline_trim(&mut self, id: RecordingId) -> Result<(), Rejection> {
        self.recording(id).ok_or(Rejection::UnknownRecording(id))?;
        let Some(i) = self.trims.iter().position(|t| t.recording == id) else { return Ok(()) };
        if matches!(self.trims[i].step, Step::Trimming { .. }) {
            return Err(Reason::BeingTrimmed.into());
        }
        let mut t = self.trims.remove(i);
        t.stop();
        self.settle(id, t.then_process);
        Ok(())
    }

    /// Starts trimming the recording's media to the part between `start` and `end` (in
    /// seconds): the user accepted the proposal, moved or not, or placed the end by hand on a
    /// recording not processed yet. Keeping the whole media is a decline.
    pub(crate) fn start_trim(&mut self, id: RecordingId, start: f64, end: f64) -> Result<(), Rejection> {
        let r = self.recording(id).ok_or(Rejection::UnknownRecording(id))?;
        if r.completed_stage.is_some() {
            return Err(Reason::AlreadyTranscribed.into());
        }
        if r.status.in_queue() || r.status == Status::Capturing {
            return Err(Reason::BeingProcessed.into());
        }
        if matches!(self.trim(id), Some(TrimState::Trimming { .. })) {
            return Err(Reason::BeingTrimmed.into());
        }
        let duration = r.duration;
        // A handle dragged to the very end lands on the duration, give or take a rounding.
        let end = if end > duration && end - duration < 0.05 { duration } else { end };
        if !(start >= 0.0 && end <= duration && end - start >= MIN_KEPT) {
            return Err(Reason::OutsideMedia.into());
        }
        if start <= 0.0 && end >= duration {
            return self.decline_trim(id);
        }
        let name = r.folder_name.clone();
        if self.folder.mp4_media(&name).is_none() {
            return Err(Reason::NotTrimmable.into());
        }
        // What an earlier trim left behind first.
        if self.folder.recover_trim(&name) {
            self.note_end(&name, &[Role::Media]);
            self.match_durations_to_media(std::slice::from_ref(&name));
        }
        self.convert_unless_in_use(id, false);
        let Some(from) = self.folder.mp4_media(&name) else { return Err(Reason::NotTrimmable.into()) };
        let staging = self.folder.trim_staging(&name);
        std::fs::create_dir_all(&staging).map_err(|e| Reason::Failed { what: Operation::PrepareTrim, detail: e.to_string() })?;
        let temporary = staging.join(TRIMMED_COPY);
        let task = self.adapters.trimmer.trim(TrimRequest { from: from.clone(), to: temporary.clone(), start, end });
        let step = Step::Trimming { task, start, end, media: from, temporary };
        match self.trims.iter_mut().find(|t| t.recording == id) {
            Some(t) => {
                // A search still running is overtaken by the user's choice.
                if let Step::Analyzing(task) = &mut t.step {
                    task.stop();
                }
                t.step = step;
                t.progress = 0.0;
            }
            None => self.trims.push(PendingTrim { recording: id, step, progress: 0.0, proposal: None, origin: TrimOrigin::Asked, then_process: false }),
        }
        Ok(())
    }

    /// Moves the analyses and the trims forward.
    pub(crate) fn advance_trims(&mut self, elapsed: f64, ev: &mut Vec<Event>) {
        let mut i = 0;
        while i < self.trims.len() {
            let id = self.trims[i].recording;
            match &mut self.trims[i].step {
                Step::Proposed(_) | Step::NotFound => {}
                Step::Analyzing(task) => match task.poll(elapsed) {
                    TaskProgress::Running(p) => self.trims[i].progress = p.clamp(0.0, 1.0),
                    TaskProgress::Done(levels) => {
                        let duration = self.recording(id).map_or(0.0, |r| r.duration);
                        let found = levels
                            .and_then(|l| find_end(&l.mac_audio, &l.microphone, l.window, &EndDetection::default()))
                            .map(|f| EndFound { end: hundredth(f.end.min(duration)), others: hundredth(f.others.min(duration)), closing: f.closing.map(|c| hundredth(c.min(duration))) })
                            .filter(|f| f.end < duration);
                        match found {
                            Some(found) => {
                                let t = &mut self.trims[i];
                                t.step = Step::Proposed(found);
                                t.proposal = Some(found);
                                ev.push(Event::TrimProposed { recording: id, end: found.end });
                            }
                            None => {
                                ev.push(Event::NoEndFound(id));
                                if !self.not_found(i) {
                                    continue;
                                }
                            }
                        }
                    }
                    TaskProgress::Failed(message) => {
                        ev.push(Event::EndSearchFailed { recording: id, message });
                        if !self.not_found(i) {
                            continue;
                        }
                    }
                },
                Step::Trimming { task, .. } => match task.poll(elapsed) {
                    TaskProgress::Running(p) => self.trims[i].progress = p.clamp(0.0, 1.0),
                    progress => {
                        let t = self.trims.remove(i);
                        let Step::Trimming { start, end, media, temporary, .. } = &t.step else { unreachable!() };
                        let (start, end, media, temporary) = (*start, *end, media.clone(), temporary.clone());
                        let result = match progress {
                            TaskProgress::Failed(e) => {
                                remove_copy(&temporary);
                                Err(e)
                            }
                            _ => self.replace_media(id, start, end, &media, &temporary),
                        };
                        match result {
                            Ok(()) => {
                                ev.push(Event::Trimmed(id));
                                self.persist(id, ev);
                                if let Some(staging) = temporary.parent() {
                                    let _ = std::fs::remove_dir(staging);
                                }
                                // The swap kept the original's name.
                                self.convert_unless_in_use(id, true);
                                self.settle(id, t.then_process);
                            }
                            Err(message) => {
                                ev.push(Event::TrimFailed { recording: id, message });
                                // The user tries again, or declines.
                                if let Some(step) = t.back() {
                                    self.trims.insert(i, PendingTrim { step, ..t });
                                    i += 1;
                                }
                            }
                        }
                        continue;
                    }
                },
            }
            i += 1;
        }
    }

    /// The search of the `i`-th pending trim gave no end. Asked by hand, the user places it;
    /// otherwise the recording goes on. Returns whether the trim is still pending.
    fn not_found(&mut self, i: usize) -> bool {
        if self.trims[i].origin == TrimOrigin::Asked {
            self.trims[i].step = Step::NotFound;
            return true;
        }
        let t = self.trims.remove(i);
        self.settle(t.recording, t.then_process);
        false
    }

    /// Puts the trimmed copy in the place of the recording's media, once checked: the right
    /// duration, the original's creation date. The swap goes through the staging folder so the
    /// recording always has a media: the original is set aside there, the copy moves into its
    /// place, then the original goes to the Trash (under its own name). Any failure puts the
    /// original back and drops the copy; the copy is never deleted while the original is not in
    /// its place. The recording then follows the trimmed media: its duration, its markers (those
    /// outside the part kept go).
    fn replace_media(&mut self, id: RecordingId, start: f64, end: f64, media: &Path, temporary: &Path) -> Result<(), String> {
        let name = self.recording(id).ok_or("enregistrement inconnu")?.folder_name.clone();
        let fail = |message: String| {
            remove_copy(temporary);
            Err(message)
        };
        let Some(duration) = mp4::duration(temporary) else { return fail("le fichier recadré est illisible".into()) };
        if (duration - (end - start)).abs() > DURATION_TOLERANCE {
            return fail(format!("le fichier recadré dure {duration:.1} s au lieu de {:.1} s", end - start));
        }
        if let Some(date) = mp4::creation_date(media)
            && let Err(e) = mp4::set_creation_date(temporary, date)
        {
            return fail(format!("{} : {e}", temporary.display()));
        }
        let Some(set_aside) = media.file_name().and_then(|n| temporary.parent().map(|s| s.join(n))) else { return fail("chemin illisible".into()) };
        if let Err(e) = std::fs::rename(media, &set_aside) {
            return fail(format!("{} : {e}", media.display()));
        }
        if let Err(e) = std::fs::rename(temporary, media) {
            // The original goes back; should even that fail, the copy stays, and the next
            // launch puts the original back ([`RecordingsFolder::recover_trim`]).
            if std::fs::rename(&set_aside, media).is_ok() {
                remove_copy(temporary);
            }
            return Err(format!("{} : {e}", media.display()));
        }
        if let Err(e) = self.adapters.trash.trash(&set_aside) {
            // Undone: the copy aside again, the original back in its place.
            if std::fs::rename(media, temporary).is_ok() {
                if std::fs::rename(&set_aside, media).is_ok() {
                    remove_copy(temporary);
                } else {
                    let _ = std::fs::rename(temporary, media);
                }
            }
            return Err(format!("l'original n'a pas pu aller à la corbeille : {e}"));
        }
        // The staging folder stays until the sheet is written (see `advance_trims`): found at
        // launch, it tells that the sheet may not match the media yet.
        self.note_end(&name, &[Role::Media]);
        let duration = hundredth(duration);
        let r = self.recording_mut(id).map_err(|e| e.to_string())?;
        r.duration = duration;
        r.markers.retain_mut(|m| {
            m.instant = hundredth(m.instant - start);
            (0.0..=duration).contains(&m.instant)
        });
        Ok(())
    }

    /// After an interrupted trim was cleaned up in these recording folders: each recording's duration
    /// (and its markers) follows the MP4 media on disk, and its sheet is rewritten if it
    /// changed. The app may have stopped after the trimmed copy took the original's place but
    /// before the sheet said the new duration.
    pub(crate) fn match_durations_to_media(&mut self, names: &[String]) {
        for name in names {
            let Some(id) = self.recordings.iter().find(|r| &r.folder_name == name).map(|r| r.id) else { continue };
            let Some(duration) = self.folder.mp4_media(name).and_then(|f| mp4::duration(&f)).map(hundredth) else { continue };
            let Ok(r) = self.recording_mut(id) else { continue };
            if (r.duration - duration).abs() < 0.05 {
                continue;
            }
            r.duration = duration;
            r.markers.retain(|m| m.instant <= duration);
            let mut ev = Vec::new();
            self.persist(id, &mut ev);
        }
    }

    /// The trim is settled (trimmed, declined, nothing found): the recording goes on as it would
    /// have without it.
    fn settle(&mut self, id: RecordingId, then_process: bool) {
        if then_process && self.recording(id).is_some_and(|r| r.status == Status::ToProcess && r.completed_stage.is_none()) {
            self.enqueue(id, Stage::Transcription);
        }
    }
}
