//! `cargo xtask engines -- <command>`: runs a command that uses the real engines (whisper,
//! pyannote, the `claude` CLI) once one of the Mac's engine slots is free. The slots are lock
//! files shared by every worktree and agent (`~/Library/Caches/greffier-agents/`), so parallel
//! agents queue instead of saturating the Mac. See docs/agents/isolation.md.

use std::fs::File;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use crate::{Failure, Result};

const USAGE: &str = "cargo xtask engines -- <command> [arguments…]";

/// How many engine commands run at once on the Mac, across all agents (the same for every caller,
/// or the limit would not hold).
const SLOTS: usize = 2;

pub fn main(args: &[String]) -> Result<()> {
    let command = match args.split_first() {
        Some((dashes, command)) if dashes == "--" => command,
        _ => return Err(Failure(format!("expected \"--\" then the command.\nusage: {USAGE}"))),
    };
    let Some((program, arguments)) = command.split_first() else {
        return Err(Failure(format!("no command after \"--\".\nusage: {USAGE}")));
    };

    let start = Instant::now();
    let (slot, _lock) = take_slot(&locks_folder()?, SLOTS)?;
    if start.elapsed() > Duration::from_secs(1) {
        eprintln!("engines: slot {slot} free after {:.0} s", start.elapsed().as_secs_f64());
    }
    let status = Command::new(program).args(arguments).status().map_err(|e| Failure(format!("{program} could not be started: {e}")))?;
    // The command's own exit code, for the caller (the slot is released on exit).
    std::process::exit(status.code().unwrap_or(1));
}

/// The shared lock files' folder, in the user's real home (the same for every worktree).
fn locks_folder() -> Result<PathBuf> {
    let folder = greffier_core::settings::real_home().join("Library/Caches/greffier-agents");
    std::fs::create_dir_all(&folder)?;
    Ok(folder)
}

/// Waits for one of `slots` engine lock files in `folder`, and holds it as long as the file is
/// open (the lock goes with the process, even if it is killed).
pub fn take_slot(folder: &std::path::Path, slots: usize) -> Result<(usize, File)> {
    take_named_slot(folder, "engines", slots)
}

/// Waits for one of the `slots` lock files `<name>-<n>.lock` in `folder` (see [`take_slot`]).
pub fn take_named_slot(folder: &std::path::Path, name: &str, slots: usize) -> Result<(usize, File)> {
    let mut told = false;
    loop {
        for slot in 0..slots {
            let file = File::create(folder.join(format!("{name}-{slot}.lock")))?;
            if file.try_lock().is_ok() {
                return Ok((slot, file));
            }
        }
        if !told {
            eprintln!("{name}: the {slots} slot(s) are taken by other agents, waiting…");
            told = true;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slot_is_held_until_its_file_is_dropped() {
        let dir = crate::TempDir::new("greffier-engines-").unwrap();
        let (a, first) = take_slot(dir.path(), 2).unwrap();
        let (b, second) = take_slot(dir.path(), 2).unwrap();
        assert_ne!(a, b);
        // Both taken: a third would wait. Releasing one frees exactly that one.
        drop(first);
        let (c, _third) = take_slot(dir.path(), 2).unwrap();
        assert_eq!(c, a);
        drop(second);
    }
}
