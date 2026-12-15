//! Deleting a recording: its whole folder goes to the Mac's trash (adapter
//! [`Trash`](crate::adapters::Trash)), so the deletion can be undone.

use crate::{Greffier, RecordingId, Reason, Rejection};

impl Greffier {
    /// Stops the recording's processing (the adapter writes into its folder), moves its folder to
    /// the trash and forgets it: it leaves the list, the search index and the fingerprints (the
    /// watch does not see it disappear). A folder already gone (deleted in the Finder before the
    /// app saw it) has nothing to throw away.
    ///
    /// If the trash refuses, the recording stays, with its folder; its processing, though, is
    /// stopped (it goes back to to-process).
    pub(crate) fn delete(&mut self, id: RecordingId) -> Result<(), Rejection> {
        let name = self.recording(id).ok_or(Rejection::UnknownRecording(id))?.folder_name.clone();
        // A trim writes into the folder too: stopped first, its copy removed, as processing is.
        self.forget_trim(id);
        if self.recording(id).is_some_and(|r| r.status.in_queue()) {
            self.remove_from_queue(id);
            self.recording_mut(id)?.status = crate::Status::ToProcess;
        }
        let folder = self.folder.folder(&name);
        if folder.exists() {
            self.adapters.trash.trash(&folder).map_err(|detail| Reason::Trash { folder_name: name.clone(), detail })?;
        }
        self.recordings.retain(|r| r.id != id);
        self.fingerprints.remove(&name);
        Ok(())
    }
}
