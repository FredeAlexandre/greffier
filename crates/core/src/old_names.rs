//! When the Greffier process gives a recording's files their current names (ADR 0008; how is in
//! `folder::old_names`): at launch, when the folder is rescanned, and just before a file is handed to
//! the player, a stage or a trim. Never while one of them uses it: those files keep their names,
//! read as they are, until it is done.

use crate::{Greffier, RecordingId};

impl Greffier {
    /// Whether something in this process may hold the recording's files open: a stage running, a
    /// trim pending (from the search for the end to the swap), or the player. A capture always
    /// writes under the current names.
    pub(crate) fn in_use(&self, id: RecordingId) -> bool {
        self.processing.as_ref().is_some_and(|p| p.recording == id) || self.trim(id).is_some() || self.played == Some(id)
    }

    /// Converts the recording's files if nothing uses them. `media_settled`: Greffier just wrote the
    /// media itself.
    pub(crate) fn convert_unless_in_use(&mut self, id: RecordingId, media_settled: bool) {
        if self.in_use(id) {
            return;
        }
        let Some(name) = self.recording(id).map(|r| r.folder_name.clone()) else { return };
        if !self.folder.old_files(&name).iter().any(|f| f.read) {
            return;
        }
        // A change made outside the app and not read yet: the next rescan reads it, then converts.
        if self.fingerprints.get(&name) != Some(&self.folder.fingerprints(&name)) {
            return;
        }
        self.convert_known(&name, media_settled);
    }

    /// Converts a folder the core has read as it is now, and notes its own changes so that no rescan
    /// takes them for changes made outside the app.
    pub(crate) fn convert_known(&mut self, name: &str, media_settled: bool) {
        if !self.folder.convert(name, media_settled) {
            return;
        }
        self.fingerprints.insert(name.to_string(), self.folder.fingerprints(name));
        let (files, old_files, summary) = (self.folder.present_roles(name), self.folder.old_files(name), self.folder.read_summary(name).ok());
        if let Some(r) = self.recordings.iter_mut().find(|r| r.folder_name == name) {
            r.files = files;
            r.old_files = old_files;
            // Its references to the renamed files may have changed.
            if let Some(md) = summary.filter(|md| *md != r.summary) {
                r.set_summary(md);
            }
        }
    }

    /// The player let go of the media given by [`Greffier::media_to_play`].
    pub fn media_closed(&mut self) {
        if let Some(id) = self.played.take() {
            self.convert_unless_in_use(id, false);
        }
    }
}
