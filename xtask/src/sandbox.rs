//! `cargo xtask sandbox`: readies this worktree's sandbox (`.sandbox/home`), the home folder of
//! every build run from `target/` (see `greffier_core::settings::sandbox`), and optionally seeds
//! its recordings folder. See docs/agents/isolation.md.

use std::path::{Path, PathBuf};

use greffier_core::settings;

use crate::{Failure, Result, root, run_unchecked, step};

const USAGE: &str = "cargo xtask sandbox [--reset] [--seed fixtures|PATH]";

pub fn main(args: &[String]) -> Result<()> {
    let mut reset = false;
    let mut seed: Option<String> = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--reset" => reset = true,
            "--seed" => seed = Some(args.next().ok_or_else(|| Failure(format!("--seed needs fixtures or a folder.\nusage: {USAGE}")))?.clone()),
            other => return Err(Failure(format!("unexpected argument \"{other}\".\nusage: {USAGE}"))),
        }
    }
    let sandbox = settings::sandbox().ok_or_else(|| Failure("no sandbox: GREFFIER_REAL_HOME=1 is set, or xtask was not built in this worktree's target/.".into()))?;
    let home = settings::home();
    if reset && home.exists() {
        step(&format!("Removing {}", home.display()));
        std::fs::remove_dir_all(&home)?;
    }
    settings::prepare_sandbox()?;
    let app = settings::app_folder();

    if let Some(seed) = seed {
        let from = match seed.as_str() {
            "fixtures" => root().join("crates/core/tests/fixtures/recordings-folder"),
            path => PathBuf::from(path),
        };
        if !from.is_dir() {
            return Err(Failure(format!("{} is not a folder.", from.display())));
        }
        let recordings = settings::suggested_folder();
        if from.canonicalize().ok().zip(sandbox.canonicalize().ok()).is_some_and(|(f, s)| f.starts_with(s)) {
            return Err(Failure(format!("{} is inside the sandbox: seed from a folder outside it.", from.display())));
        }
        step(&format!("Seeding {} from {}", recordings.display(), from.display()));
        clone_dir(&from, &recordings)?;
        settings::choose_recordings_folder(&app, &recordings).map_err(Failure)?;
    }

    let remembered = settings::PersistedSettings::read(&app);
    println!("sandbox      {}", sandbox.display());
    println!("home         {}", home.display());
    println!("app folder   {}  (models and python link to your real ones)", app.display());
    match remembered.recordings_folder {
        Some(folder) => println!("recordings   {}", folder.display()),
        None => println!("recordings   none chosen: the app opens on its welcome page (--seed fixtures|PATH)"),
    }
    println!("headless     target/debug/greffier --scene NAME --snap OUT.png   (docs/agents/isolation.md)");
    Ok(())
}

/// Replaces `to` with a copy of `from`: an APFS clone (`cp -c`, instant, no extra space until a
/// file changes) on the same volume, a plain copy across volumes.
fn clone_dir(from: &Path, to: &Path) -> Result<()> {
    if to.exists() {
        std::fs::remove_dir_all(to)?;
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    for flags in [["-c", "-R"].as_slice(), ["-R"].as_slice()] {
        let mut args: Vec<&std::ffi::OsStr> = flags.iter().map(std::ffi::OsStr::new).collect();
        args.extend([from.as_os_str(), to.as_os_str()]);
        if run_unchecked("cp", &args)?.status.success() {
            return Ok(());
        }
        let _ = std::fs::remove_dir_all(to);
    }
    Err(Failure(format!("could not copy {} to {}.", from.display(), to.display())))
}
