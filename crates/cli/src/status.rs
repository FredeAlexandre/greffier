//! `greffier status`: where processing stands. Without a recording, the recordings that are not
//! done; with one, its status, last completed stage and failure. Read from the files; the
//! process's live data (rank in the queue, progress, time remaining), when a [`crate::LiveSource`]
//! gives it, takes over the same output.

use greffier_core::{Kind, Status};
use serde::Serialize;

use crate::reading::{Entry, RecordingJson, Reading};
use crate::{Context, Failure, HELP, args, text};

/// A recording's status in JSON: the recording, plus what only the running process knows.
#[derive(Serialize)]
struct StatusJson {
    #[serde(flatten)]
    recording: RecordingJson,
    /// Place in the queue, from 1.
    rank: Option<usize>,
    /// The running stage's progress, from 0 to 1.
    progress: Option<f64>,
    /// Seconds until processed.
    time_remaining: Option<u64>,
}

impl StatusJson {
    fn new(e: &Entry, reading: &Reading) -> StatusJson {
        let live = e.live.as_ref();
        StatusJson {
            recording: RecordingJson::new(e, &reading.folder),
            rank: live.and_then(|l| l.rank),
            progress: live.and_then(|l| match l.status {
                Status::Running { progress, .. } => Some(progress),
                _ => None,
            }),
            time_remaining: live.and_then(|l| l.time_remaining).map(|t| t.max(0.0).round() as u64),
        }
    }
}

/// The order of the recordings not done: what is moving first, then what needs the user.
fn order(s: &Status) -> u8 {
    match s {
        Status::Capturing => 0,
        Status::Running { .. } => 1,
        Status::Pending(_) => 2,
        Status::Failed { .. } => 3,
        Status::CaptureInterrupted => 4,
        Status::ToProcess => 5,
        Status::Done => 6,
    }
}

pub(crate) fn run(cx: &Context, args: &[String]) -> Result<String, Failure> {
    let a = args::parse(args, &["--json"], &[])?;
    if a.help() {
        return Ok(HELP.into());
    }
    a.at_most(1)?;
    // What the process already running knows (it is never launched for this).
    let live: Context;
    let cx = match (&cx.live, &cx.process, &cx.recordings_folder) {
        (None, Some(process), Some(folder)) if folder.is_dir() => match process.snapshot(folder) {
            Some(snapshot) => {
                live = Context { recordings_folder: Some(folder.clone()), app_folder: cx.app_folder.clone(), live: Some(Box::new(snapshot)), process: None };
                &live
            }
            None => cx,
        },
        _ => cx,
    };
    let reading = Reading::open(cx)?;
    let json = a.flag("--json");
    if let Some(query) = a.positionals.first() {
        let e = reading.find(query)?;
        if json {
            return Ok(crate::json(&StatusJson::new(&e, &reading)));
        }
        let m = &e.recording;
        let kind = if m.kind == Kind::Session { "Kind: session\n" } else { "" };
        let mut s = format!("{} · {}\n{kind}Status: {}\n", e.identifier, m.title, text::status(m, e.live.as_ref()));
        s += &format!("Completed stage: {}\n", m.completed_stage.map_or("none", text::stage));
        if let Status::Failed { message, .. } = &m.status {
            s += &format!("Error: {message}\n");
        }
        return Ok(s);
    }
    let mut entries: Vec<Entry> = reading.all().into_iter().filter(|e| e.recording.status != Status::Done).collect();
    entries.sort_by_key(|e| order(&e.recording.status));
    if json {
        return Ok(crate::json(&entries.iter().map(|e| StatusJson::new(e, &reading)).collect::<Vec<_>>()));
    }
    if entries.is_empty() {
        return Ok("Nothing in progress.\n".into());
    }
    Ok(entries
        .iter()
        .map(|e| {
            let m = &e.recording;
            let error = match &m.status {
                Status::Failed { message, .. } => format!(" · {message}"),
                _ => String::new(),
            };
            format!("{} · {} · {}{}{error}\n", e.identifier, text::status(m, e.live.as_ref()), text::kind_mark(m.kind), m.title)
        })
        .collect())
}
