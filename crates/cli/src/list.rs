//! `greffier list`: the recordings, most recent first, one line each:
//! `identifier · duration · status · title`, with `session` before the title of a session.

use greffier_core::playback_timestamp;

use crate::reading::{RecordingJson, Reading};
use crate::text::{self, Day};
use crate::{Context, Failure, HELP, args};

pub(crate) fn run(cx: &Context, args: &[String]) -> Result<String, Failure> {
    let a = args::parse(args, &["--json"], &["--kind", "--date", "--since", "--until", "--limit"])?;
    if a.help() {
        return Ok(HELP.into());
    }
    a.at_most(0)?;
    let days = |option: &str| -> Result<Option<(Day, Day)>, Failure> {
        a.value(option).map(|d| text::days(d).ok_or_else(|| Failure::Usage(format!("invalid date: \"{d}\" (YYYY-MM-DD or YYYY-MM)")))).transpose()
    };
    let (date, since, until) = (days("--date")?, days("--since")?, days("--until")?);
    let limit = match a.value("--limit") {
        Some(n) => Some(n.parse::<usize>().ok().filter(|n| *n > 0).ok_or_else(|| Failure::Usage(format!("--limit needs a number: \"{n}\"")))?),
        None => None,
    };
    let kind = a.kind()?;
    let reading = Reading::open(cx)?;
    let first = since.map(|d| d.0).into_iter().chain(date.map(|d| d.0)).max();
    let last = until.map(|d| d.1).into_iter().chain(date.map(|d| d.1)).min();
    let entries: Vec<_> = reading
        .all()
        .into_iter()
        .filter(|e| {
            let s = e.recording.start;
            let day = (s.year, s.month, s.day);
            first.is_none_or(|f| day >= f) && last.is_none_or(|l| day <= l) && kind.is_none_or(|k| k == e.recording.kind)
        })
        .take(limit.unwrap_or(usize::MAX))
        .collect();
    if a.flag("--json") {
        return Ok(crate::json(&entries.iter().map(|e| RecordingJson::new(e, &reading.folder)).collect::<Vec<_>>()));
    }
    if entries.is_empty() {
        return Ok("No recordings.\n".into());
    }
    Ok(entries.iter().map(|e| format!("{} · {} · {} · {}{}\n", e.identifier, playback_timestamp(e.recording.duration), text::status(&e.recording, e.live.as_ref()), text::kind_mark(e.recording.kind), e.recording.title)).collect())
}
