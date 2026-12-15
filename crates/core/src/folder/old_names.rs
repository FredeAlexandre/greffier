//! The names Greffier gave its files before ADR 0008, and their conversion.
//!
//! ```text
//! … - réunion.md            → … - fiche.md
//! … - enregistrement.<ext>  → … - média.<ext>
//! sessions:                 → sessions_claude:     (in the sheet)
//! ```
//!
//! Everything that reads looks for a file under its current name, then under its old one
//! ([`RecordingsFolder::on_disk`], [`RecordingsFolder::media`]), so a recording reads the same
//! before, during and after its conversion. Only the Greffier process converts
//! ([`RecordingsFolder::convert`]); the command line reads and leaves the names alone (ADR 0006).
//!
//! The conversion never loses anything:
//!
//! - Each file is renamed in its folder by a single system call that refuses to replace an existing
//!   file. On a disk that cannot promise that, the old name stays.
//! - Each file is converted on its own: stopped anywhere, the next pass finishes.
//! - When a file already bears the current name, the old one next to it stays where it is, unread,
//!   and is reported ([`OldFile`]).
//! - The media's content is never opened. In the sheet and the summary, only the key and the
//!   references to the renamed files change: the rest, unknown keys included, stays as written.

use std::path::Path;
use std::time::Duration;

use super::{MEDIA_EXTENSIONS, RecordingsFolder, Role, import, write_atomically};

/// The sheet's suffix before ADR 0008.
const OLD_SHEET: &str = "réunion.md";
/// The media's suffix before ADR 0008, without its extension.
const OLD_MEDIA: &str = "enregistrement";
/// The old suffixes without their extension, as they end an imported file's name.
pub(super) const OLD_ROLES: [&str; 2] = ["réunion", OLD_MEDIA];

/// A media modified less than this ago may still be being written, by a copy in the Finder or by
/// another Greffier's capture (which writes every 2 s): it keeps its name for now.
const SETTLED: Duration = Duration::from_secs(60);

/// A file of a recording that still bears its old name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OldFile {
    pub role: Role,
    /// What follows `<folder name> - `: `réunion.md`, `enregistrement.m4a`…
    pub suffix: String,
    /// Whether Greffier reads it. If not, a file under the current name is read instead, and this
    /// one is left untouched.
    pub read: bool,
}

impl RecordingsFolder {
    /// A recording's sheet under its old name.
    pub(super) fn old_sheet(&self, name: &str) -> std::path::PathBuf {
        self.suffixed(name, OLD_SHEET)
    }

    /// `<name>/<name> - enregistrement.<extension>`.
    pub(crate) fn old_media_file(&self, name: &str, extension: &str) -> std::path::PathBuf {
        self.suffixed(name, &format!("{OLD_MEDIA}.{extension}"))
    }

    /// The recording's files that still bear an old name.
    pub fn old_files(&self, name: &str) -> Vec<OldFile> {
        let mut files = Vec::new();
        if self.old_sheet(name).is_file() {
            files.push(OldFile { role: Role::Sheet, suffix: OLD_SHEET.into(), read: !self.file(name, Role::Sheet).is_file() });
        }
        let old_media = MEDIA_EXTENSIONS.iter().map(|e| (e, self.old_media_file(name, e))).filter(|(_, f)| f.is_file());
        let mut media = None;
        for (extension, file) in old_media {
            let read = *media.get_or_insert_with(|| self.media(name)) == Some(file);
            files.push(OldFile { role: Role::Media, suffix: format!("{OLD_MEDIA}.{extension}"), read });
        }
        files
    }

    /// Gives the recording's files their current names, and the sheet its current key. Returns
    /// whether anything changed. What cannot be renamed stays readable under its old name, for the
    /// next pass.
    ///
    /// The caller makes sure that nothing in this process uses the files. `media_settled` says
    /// that nothing outside does either; otherwise a media modified within [`SETTLED`] keeps the
    /// whole recording as it is, as does an original waiting in an interrupted trim's staging
    /// folder (its recovery goes by its name).
    pub(crate) fn convert(&self, name: &str, media_settled: bool) -> bool {
        if self.trimmed_original(name).is_some() {
            return false;
        }
        let old = self.old_files(name);
        let path = |f: &OldFile| self.suffixed(name, &f.suffix);
        if !media_settled && old.iter().any(|f| f.role == Role::Media && f.read && being_written(&path(f))) {
            return false;
        }
        let mut changed = false;
        for f in old.iter().filter(|f| f.read) {
            let to = match f.role {
                Role::Media => self.media_file(name, &import::extension(&path(f))),
                role => self.file(name, role),
            };
            changed |= rename_without_replacing(&path(f), &to);
        }
        changed |= self.rewrite(name, Role::Sheet, |md| current_key(&self.current_references(name, md)).replace(&format!("- [Enregistrement](<{name} - média."), &format!("- [Média](<{name} - média.")));
        changed |= self.rewrite(name, Role::Summary, |md| self.current_references(name, md));
        changed
    }

    /// Rewrites a Markdown file if `edit` changes it. An unreadable file, or one that cannot be
    /// written, stays as it is.
    fn rewrite(&self, name: &str, role: Role, edit: impl Fn(&str) -> String) -> bool {
        let path = self.on_disk(name, role);
        let Ok(md) = std::fs::read_to_string(&path) else { return false };
        let edited = edit(&md);
        edited != md && write_atomically(&path, &edited).is_ok()
    }

    /// `md` with its references to the recording's sheet and media (`[[<name> - réunion]]`,
    /// `<name> - enregistrement.mp4`) led to their current names. Only a reference to a file that
    /// no longer exists, and does under its current name, changes.
    fn current_references(&self, name: &str, md: &str) -> String {
        let mut md = md.to_string();
        if self.file(name, Role::Sheet).is_file() && !self.old_sheet(name).is_file() {
            // With its extension, or as an Obsidian link: `[[…]]`, `[[…|label]]`, `[[…#section]]`.
            md = replace_before(&md, &format!("{name} - réunion"), &format!("{name} - fiche"), |next| next.starts_with(".md") || next.starts_with([']', '|', '#']));
        }
        for e in MEDIA_EXTENSIONS {
            let old = format!("{name} - {OLD_MEDIA}.{e}");
            if md.contains(&old) && self.media_file(name, e).is_file() && !self.old_media_file(name, e).is_file() {
                md = replace_before(&md, &old, &format!("{name} - média.{e}"), |next| !next.starts_with(char::is_alphanumeric));
            }
        }
        md
    }
}

/// The sheet with its `sessions:` key named `sessions_claude:`. A sheet with both keys stays as it
/// is: reading it takes both ([`super::sheet::Sheet::read`]), and Greffier's next write keeps one.
fn current_key(md: &str) -> String {
    let start = if md.starts_with('\u{feff}') { '\u{feff}'.len_utf8() } else { 0 } + 3;
    if !md.trim_start_matches('\u{feff}').starts_with("---") {
        return md.to_string();
    }
    let Some(end) = md[start..].find("\n---").map(|i| start + i + 1) else { return md.to_string() };
    let header = &md[start..end];
    if header.contains("\nsessions_claude:") {
        return md.to_string();
    }
    format!("{}{}{}", &md[..start], header.replacen("\nsessions:", "\nsessions_claude:", 1), &md[end..])
}

/// `text` with each `from` replaced by `to` where what follows it passes `next`.
fn replace_before(text: &str, from: &str, to: &str, next: impl Fn(&str) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(from) {
        let after = &rest[i + from.len()..];
        out.push_str(&rest[..i]);
        out.push_str(if next(after) { to } else { from });
        rest = after;
    }
    out + rest
}

/// Whether the file was modified too recently to be sure that nothing is still writing it.
fn being_written(path: &Path) -> bool {
    let modified = std::fs::metadata(path).and_then(|m| m.modified());
    modified.is_ok_and(|t| t.elapsed().is_ok_and(|age| age < SETTLED))
}

/// Renames `from` to `to`, unless something already bears that name: the system checks and renames
/// in one step (`RENAME_EXCL`), and refuses on a disk that cannot. Returns whether it did.
fn rename_without_replacing(from: &Path, to: &Path) -> bool {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rename_never_replaces_a_file() {
        let folder = std::env::temp_dir().join(format!("greffier-old-names-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (from, to) = (folder.join("réunion.md"), folder.join("fiche.md"));
        std::fs::write(&from, "old").unwrap();
        std::fs::write(&to, "current").unwrap();

        // Even if the file appeared after the conversion looked.
        assert!(!rename_without_replacing(&from, &to));
        assert_eq!((std::fs::read_to_string(&from).unwrap(), std::fs::read_to_string(&to).unwrap()), ("old".into(), "current".into()));

        std::fs::remove_file(&to).unwrap();
        assert!(rename_without_replacing(&from, &to));
        assert!(!from.exists());
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "old");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn only_the_header_key_changes() {
        let md = "\u{feff}---\r\ntitre: \"sessions: 3\"\r\nsessions: # ids\r\n  bilan: \"x\"\r\n---\r\n\r\nsessions:\n";
        assert_eq!(current_key(md), md.replace("\r\nsessions: # ids", "\r\nsessions_claude: # ids"));
        for unchanged in ["", "---", "sessions:\n", "---\nsessions:\n", "texte\n---\nsessions:\n---\n", "---\nsessions_claude:\n  bilan: \"x\"\nsessions:\n  bilan: \"y\"\n---\n"] {
            assert_eq!(current_key(unchanged), unchanged);
        }
    }
}
