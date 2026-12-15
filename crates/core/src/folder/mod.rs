//! The recordings folder (ADR 0001): one subfolder per recording, named
//! `YYYY-MM-DD HHhMM - Title`, whose files each repeat that name followed by their role.
//!
//! This module names the folders and files, and reads everything that exists, including
//! incomplete recordings (a media alone, a media and its transcription…).
//! File fingerprints (`watch`) tell what changed outside the app; `renaming` follows the
//! title; `old_names` reads and converts the names files had before ADR 0008. A deleted recording goes whole to the Mac's trash (`Trash` adapter, see
//! `Greffier::delete`).

pub mod sheet;
pub(crate) mod import;
pub(crate) mod mp4;
mod old_names;
mod renaming;
pub mod watch;
pub mod transcription;

pub use mp4::{creation_date as mp4_creation_date, duration as mp4_duration, leading_video_gap as mp4_leading_video_gap};

/// Whether a media file has a picture to show: an MP4 or QuickTime file with a video
/// track. An audio file (`.wav`, `.mp3`…) or an MP4 with sound only (an `.m4a` turned into
/// `.mp4`) has none, and plays as audio. A file whose `moov` cannot be read is judged by its
/// extension.
pub fn has_picture(path: &Path) -> bool {
    mp4::has_video(path).unwrap_or_else(|| import::VIDEO_EXTENSIONS.contains(&import::extension(path).as_str()))
}

use std::path::{Path, PathBuf};

use crate::recording::{Stage, RecordingId, Recording, Status};
use sheet::Sheet;
use transcription::StructuredTranscription;
pub use old_names::OldFile;
pub use import::{FileKind, Import, ImportError, MEDIA_EXTENSIONS};
use crate::time::DateTime;

/// The role of a file in a recording's folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
pub enum Role {
    Sheet,
    Summary,
    ReadableTranscription,
    StructuredTranscription,
    Media,
}

impl Role {
    pub const ALL: [Role; 5] = [Role::Sheet, Role::Summary, Role::ReadableTranscription, Role::StructuredTranscription, Role::Media];

    pub fn suffix(self) -> &'static str {
        match self {
            Role::Sheet => "fiche.md",
            Role::Summary => "bilan.md",
            Role::ReadableTranscription => "transcription.md",
            Role::StructuredTranscription => "transcription.json",
            Role::Media => "média.mp4",
        }
    }
}

const FORBIDDEN: [char; 9] = ['/', '\\', ':', '*', '?', '"', '<', '>', '|'];

/// `YYYY-MM-DD HHhMM - Title`, with the title's forbidden characters turned into dashes.
pub fn folder_name(start: DateTime, title: &str) -> String {
    let title: String = title.chars().map(|c| if FORBIDDEN.contains(&c) || c.is_control() { '-' } else { c }).collect();
    format!("{} - {}", start.timestamp(), title.trim())
}

/// Reads `YYYY-MM-DD HHhMM - Title`: the start and the title (without a collision's "(2)").
pub fn read_folder_name(name: &str) -> Option<(DateTime, String)> {
    let b = name.as_bytes();
    if name.get(16..19) != Some(" - ") {
        return None;
    }
    let n = |a: usize, z: usize| -> Option<u32> { name.get(a..z).filter(|x| x.bytes().all(|c| c.is_ascii_digit()))?.parse().ok() };
    if b[4] != b'-' || b[7] != b'-' || b[10] != b' ' || b[13] != b'h' {
        return None;
    }
    let start = DateTime::new(n(0, 4)? as i32, n(5, 7)? as u8, n(8, 10)? as u8, n(11, 13)? as u8, n(14, 16)? as u8);
    if !(1..=12).contains(&start.month) || !(1..=31).contains(&start.day) || start.hour > 23 || start.minute > 59 {
        return None;
    }
    let mut title = name[19..].trim();
    if let Some(without) = title.strip_suffix(')').and_then(|t| t.rsplit_once(" (")).filter(|(_, n)| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit())) {
        title = without.0;
    }
    Some((start, title.to_string()))
}

#[derive(Clone, Debug)]
pub struct RecordingsFolder {
    root: PathBuf,
}

impl RecordingsFolder {
    pub fn new(root: impl Into<PathBuf>) -> RecordingsFolder {
        RecordingsFolder { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// A recording's folder.
    pub fn folder(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    /// A recording's file, under its current name: `<name>/<name> - <role>`. To read a file that may
    /// still bear its old name, see [`RecordingsFolder::on_disk`] and [`RecordingsFolder::media`].
    pub fn file(&self, name: &str, role: Role) -> PathBuf {
        self.suffixed(name, role.suffix())
    }

    fn suffixed(&self, name: &str, suffix: &str) -> PathBuf {
        self.folder(name).join(format!("{name} - {suffix}"))
    }

    /// A recording's file where it is on disk: under its current name, otherwise under the name it
    /// had before ADR 0008 if it still bears it. A file that does not exist is where Greffier would
    /// write it. The media may also have another extension: see [`RecordingsFolder::media`].
    pub fn on_disk(&self, name: &str, role: Role) -> PathBuf {
        let current = self.file(name, role);
        let old = match role {
            Role::Sheet => self.old_sheet(name),
            Role::Media => return self.media(name).unwrap_or(current),
            _ => return current,
        };
        if !current.is_file() && old.is_file() { old } else { current }
    }

    /// Creates a recording's folder if it does not exist.
    pub fn create(&self, name: &str) -> Result<(), String> {
        let d = self.folder(name);
        std::fs::create_dir_all(&d).map_err(|e| format!("{} : {e}", d.display()))
    }

    /// A recording's summary, as it is on disk.
    pub fn read_summary(&self, name: &str) -> Result<String, String> {
        std::fs::read_to_string(self.file(name, Role::Summary)).map_err(|e| e.to_string())
    }

    /// The names of the recording folders, most recent first. Anything that does not follow the
    /// naming rule is ignored.
    pub fn names(&self) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(&self.root) else { return vec![] };
        let mut names: Vec<(DateTime, String)> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|e| e.file_name().into_string().ok())
            .filter_map(|name| Some((read_folder_name(&name)?.0, name)))
            .collect();
        names.sort_by(|a, b| b.cmp(a));
        names.into_iter().map(|(_, name)| name).collect()
    }

    /// The files present in a recording's folder.
    pub fn present_roles(&self, name: &str) -> Vec<Role> {
        Role::ALL.into_iter().filter(|r| if *r == Role::Media { self.media(name).is_some() } else { self.on_disk(name, *r).is_file() }).collect()
    }

    /// A recording's media as it is on disk: `… - média.mp4`, or another imported
    /// media file that keeps its extension (`… - média.m4a`); otherwise the same under the name
    /// it had before ADR 0008 (`… - enregistrement.mp4`).
    pub fn media(&self, name: &str) -> Option<PathBuf> {
        // `mp4` comes first in the extensions.
        let current = MEDIA_EXTENSIONS.iter().map(|e| self.media_file(name, e));
        let old = MEDIA_EXTENSIONS.iter().map(|e| self.old_media_file(name, e));
        current.chain(old).find(|f| f.is_file())
    }

    /// The recording's media if it is an MP4, the only one Greffier trims.
    pub(crate) fn mp4_media(&self, name: &str) -> Option<PathBuf> {
        self.media(name).filter(|f| import::extension(f) == "mp4")
    }

    /// `<name>/<name> - média.<extension>`.
    pub fn media_file(&self, name: &str, extension: &str) -> PathBuf {
        self.suffixed(name, &format!("média.{extension}"))
    }

    /// All the recordings in the folder, most recent first, numbered from `first_id`.
    pub fn read_all(&self, first_id: RecordingId) -> Vec<Recording> {
        self.names().iter().zip(first_id..).filter_map(|(name, id)| self.read(name, id)).collect()
    }

    /// A folder's recording, with what it contains. An unreadable file counts as absent: the
    /// recording shows with the rest.
    ///
    /// - Without a sheet: start and title come from the folder name; done if there is a
    ///   summary, to process otherwise.
    /// - The last completed stage is inferred from the files (structured transcription, review
    ///   in its log, summary), capped by the sheet's and by the pending or failed stage.
    /// - A capture in progress in the sheet is read back as interrupted (the app stopped).
    /// - The duration: the sheet's, otherwise the media's, otherwise the end of the last
    ///   utterance.
    pub fn read(&self, name: &str, id: RecordingId) -> Option<Recording> {
        let (start, title) = read_folder_name(name)?;
        let files = self.present_roles(name);
        let read = |role: Role| if files.contains(&role) { std::fs::read_to_string(self.on_disk(name, role)).ok() } else { None };
        let mut r = Recording::new(id, name.to_string(), start, 0.0);
        r.title = title;
        let mut done = None;
        if let Some(t) = read(Role::StructuredTranscription).and_then(|j| StructuredTranscription::read(&j).ok()) {
            t.apply(&mut r);
            done = Some(if r.review.is_some() { Stage::Review } else { Stage::Transcription });
        }
        if let Some(md) = read(Role::Summary) {
            r.brief = crate::summary::brief(&md);
            r.set_summary(md);
            done = Some(Stage::Summary);
        }
        match read(Role::Sheet).and_then(|md| Sheet::read(&md).ok()) {
            Some(f) => {
                f.apply(&mut r);
                done = done.min(f.completed_stage);
                if let Status::Pending(e) | Status::Running { stage: e, .. } | Status::Failed { stage: e, .. } = r.status {
                    done = done.min(e.previous());
                }
                r.status = match r.status {
                    Status::Capturing => Status::CaptureInterrupted,
                    Status::Done if done != Some(Stage::Summary) => Status::ToProcess,
                    s => s,
                };
            }
            None => r.status = if done == Some(Stage::Summary) { Status::Done } else { Status::ToProcess },
        }
        r.completed_stage = done;
        if r.duration <= 0.0 {
            let video = self.media(name).and_then(|f| mp4::duration(&f));
            r.duration = video.or_else(|| r.utterances.iter().map(|x| x.end).reduce(f64::max)).unwrap_or(0.0);
        }
        r.files = files;
        r.old_files = self.old_files(name);
        Some(r)
    }

    /// Writes the sheet and, if there is a transcription, the structured and readable
    /// transcriptions. The summary (written by the agent) and the media is not included.
    /// Each file is written alongside then renamed, so a reader never sees it half-written.
    pub fn write(&self, r: &Recording) -> Result<(), String> {
        self.write_files(r).map(|_| ())
    }

    /// Like [`RecordingsFolder::write`], and returns the roles of the files written.
    pub fn write_files(&self, r: &Recording) -> Result<Vec<Role>, String> {
        let name = &r.folder_name;
        let folder = self.folder(name);
        std::fs::create_dir_all(&folder).map_err(|e| format!("{} : {e}", folder.display()))?;
        // As on disk: a recording not converted yet keeps its old names, links included.
        let media = self.on_disk(name, Role::Media);
        let media = media.file_name().and_then(|f| f.to_str()).and_then(|f| f.strip_prefix(name)?.strip_prefix(" - ")).unwrap_or(Role::Media.suffix());
        write_atomically(&self.on_disk(name, Role::Sheet), &Sheet::from_recording(r).markdown(name, media))?;
        if r.completed_stage.is_some() || !r.utterances.is_empty() {
            write_atomically(&self.file(name, Role::StructuredTranscription), &StructuredTranscription::from_recording(r).json())?;
            write_atomically(&self.file(name, Role::ReadableTranscription), &transcription::readable_transcription(r))?;
            return Ok(vec![Role::Sheet, Role::StructuredTranscription, Role::ReadableTranscription]);
        }
        Ok(vec![Role::Sheet])
    }

    /// A free folder name for a new recording ("(2)", "(3)"… if needed).
    pub fn available_name(&self, start: DateTime, title: &str) -> String {
        let base = folder_name(start, title);
        let mut name = base.clone();
        let mut n = 2;
        while self.folder(&name).exists() {
            name = format!("{base} ({n})");
            n += 1;
        }
        name
    }
}

fn write_atomically(path: &Path, content: &str) -> Result<(), String> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("fichier");
    let temporary = path.with_file_name(format!(".{name}.greffier"));
    std::fs::write(&temporary, content).and_then(|()| std::fs::rename(&temporary, path)).map_err(|e| {
        let _ = std::fs::remove_file(&temporary);
        format!("{} : {e}", path.display())
    })
}
