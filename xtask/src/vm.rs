//! `cargo xtask vm`: a throwaway macOS virtual machine (Tart) for what needs macOS itself (a real
//! window and focus, the Dock, the menu bar, the installed app, ScreenCaptureKit), so it never
//! runs on the user's desktop. See docs/agents/isolation.md.
//!
//!     cargo xtask vm image                                  build the `greffier-qa` image (once)
//!     cargo xtask vm run [--app] [--dir PATH] -- <command>  run a command in a fresh clone of it
//!
//! `image` starts from `greffier-base`, Cirrus Labs' macOS image (`tart clone
//! ghcr.io/cirruslabs/macos-golden-gate-base:latest greffier-base`): automatic login, no
//! screen lock, passwordless sudo, Tart's guest agent allowed to drive the UI and read the screen.
//! It adds the BlackHole virtual audio device (the VM has no audio of the host: `--no-audio`) and
//! grants Greffier's bundle the screen, system audio and microphone permissions. During a run, the
//! capture reminders macOS 27 shows are answered "Allow" ([`ALLOW_CAPTURE_LOOP`]).
//!
//! The bundle `--app` installs is signed ad hoc: no keychain, so no password prompt on the Mac.
//!
//! `run` waits for the VM slot (one VM at a time on the Mac, through a lock file shared by every
//! worktree), clones `greffier-qa`, starts the clone without a window, shares `--dir` with it
//! (`/Volumes/My Shared Files/work`, the command's working folder: scripts in, screenshots out),
//! with `--app` installs this worktree's `Greffier.app` in its `/Applications`, runs the
//! command through the guest agent, then deletes the clone.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::{Failure, Result, engines, install_app, root, run, run_unchecked, step};

const USAGE: &str = "cargo xtask vm image
    cargo xtask vm run [--app] [--dir PATH] -- <command> [arguments…]";

/// The image Cirrus Labs publishes, cloned once by the user.
const BASE: &str = "greffier-base";
const BASE_SOURCE: &str = "ghcr.io/cirruslabs/macos-golden-gate-base:latest";
/// The image `vm image` prepares, cloned by every `vm run`.
const IMAGE: &str = "greffier-qa";
/// VMs at once on the Mac: macOS allows two, the Mac's memory (and the agents' builds) one.
const SLOTS: usize = 1;
const CPUS: &str = "4";
const MEMORY_MB: &str = "6144";
/// Where `--dir` appears in the guest.
const GUEST_WORK: &str = "/Volumes/My Shared Files/work";

pub fn main(args: &[String]) -> Result<()> {
    match args.split_first() {
        Some((task, rest)) if task == "image" && rest.is_empty() => image(),
        Some((task, rest)) if task == "run" => run_command(rest),
        _ => Err(Failure(format!("usage: {USAGE}"))),
    }
}

/// Builds `greffier-qa` from `greffier-base`.
fn image() -> Result<()> {
    tart_ready()?;
    if !vm_exists(BASE)? {
        return Err(Failure(format!("no {BASE} VM: clone it once with `tart clone {BASE_SOURCE} {BASE}` (about 38 GB).")));
    }
    let _slot = vm_slot()?;
    // Built under another name, renamed once complete: a failure never leaves a half-made image.
    let building = format!("{IMAGE}-building");
    if vm_exists(&building)? {
        run("tart", &["delete", &building])?;
    }
    step(&format!("Cloning {BASE} into {building}"));
    run("tart", &["clone", BASE, &building])?;
    let result = prepare_image(&building);
    if result.is_err() {
        let _ = run_unchecked("tart", &["delete", &building]);
        return result;
    }
    if vm_exists(IMAGE)? {
        run("tart", &["delete", IMAGE])?;
    }
    run("tart", &["rename", &building, IMAGE])?;
    println!("{IMAGE} is ready: cargo xtask vm run [--app] -- <command>");
    Ok(())
}

/// Installs and configures what `greffier-qa` adds to the base image, in the VM `name`.
fn prepare_image(name: &str) -> Result<()> {
    run("tart", &["set", name, "--cpu", CPUS, "--memory", MEMORY_MB])?;
    let mut vm = Running::start(name, None)?;
    step("Installing BlackHole (virtual audio device), routing the sound through it");
    vm.exec(&["/bin/zsh", "-lc", "brew install --cask blackhole-2ch && brew install switchaudio-osx"])?;
    step("Granting Greffier the screen, system audio and microphone permissions");
    vm.exec(&["sudo", "/bin/bash", "-c", &grant_script(install_app::BUNDLE_IDENTIFIER)])?;
    // BlackHole is only usable after a restart: it becomes the output and the input then, so a
    // sound played in the VM is both the Mac audio and what the microphone hears.
    step("Restarting to load BlackHole");
    vm.shut_down()?;
    let mut vm = Running::start(name, None)?;
    vm.exec(&["/bin/zsh", "-lc", "for t in output system input; do /opt/homebrew/bin/SwitchAudioSource -t $t -s 'BlackHole 2ch'; done"])?;
    step(&format!("Shutting {name} down"));
    vm.shut_down()
}

/// The shell script that grants `bundle` the capture permissions in the guest's system and user
/// permission databases (SIP is off in Cirrus Labs' images). macOS 27 keeps the user database in a
/// container that only the running `tccd` reveals.
fn grant_script(bundle: &str) -> String {
    let services = ["kTCCServiceScreenCapture", "kTCCServiceAudioCapture", "kTCCServiceMicrophone"];
    let values: Vec<String> = services.iter().map(|s| format!("('{s}', '{bundle}', 0, 2, 0, 1, NULL, 'UNUSED')")).collect();
    let sql = format!(
        "INSERT OR REPLACE INTO access (service, client, client_type, auth_value, auth_reason, auth_version, indirect_object_identifier_type, indirect_object_identifier) VALUES {};",
        values.join(", ")
    );
    // Scripts run through Tart's guest agent also drive System Events (osascript keystrokes, menus).
    let events = "INSERT OR REPLACE INTO access (service, client, client_type, auth_value, auth_reason, auth_version, indirect_object_identifier_type, indirect_object_identifier) VALUES ('kTCCServiceAppleEvents', '$agent', 1, 2, 0, 1, 0, 'com.apple.systemevents');";
    format!(
        r#"set -euo pipefail
agent=$(realpath /opt/homebrew/bin/tart-guest-agent)
sqlite3 "/Library/Application Support/com.apple.TCC/TCC.db" "{sql}"
user_db=$(lsof -a -u admin -c tccd -Fn | sed -n 's|^n\(.*/com.apple.TCC/TCC.db\)$|\1|p' | grep -v '^/Library/' | head -1)
if [ -z "$user_db" ]; then user_db="/Users/admin/Library/Application Support/com.apple.TCC/TCC.db"; fi
sqlite3 "$user_db" "{sql}"
sqlite3 "$user_db" "{events}"
sqlite3 "/Library/Application Support/com.apple.TCC/TCC.db" "{events}"
echo "granted in /Library and $user_db""#
    )
}

/// macOS 27 asks, in a window over the screen, whether an app that captures the screen without the
/// system picker (Greffier, `screencapture` through the guest agent) may go on, and asks again every
/// month. This loop answers "Allow" to those windows only (the buttons "Allow" and "Open System
/// Settings"), so they never cover a screenshot; Greffier's own permission prompts stay.
const ALLOW_CAPTURE_LOOP: &str = r#"while true; do osascript -e 'tell application "System Events"
  repeat with w in (every window of process "UserNotificationCenter")
    try
      if (exists button "Allow" of w) and (exists button "Open System Settings" of w) then click button "Allow" of w
    end try
  end repeat
end tell' >/dev/null 2>&1; sleep 1; done"#;

/// Runs a command in a fresh clone of `greffier-qa`.
fn run_command(args: &[String]) -> Result<()> {
    let (options, command) = match args.iter().position(|a| a == "--") {
        Some(i) => (&args[..i], &args[i + 1..]),
        None => return Err(Failure(format!("missing \"--\" before the command.\nusage: {USAGE}"))),
    };
    if command.is_empty() {
        return Err(Failure(format!("no command after \"--\".\nusage: {USAGE}")));
    }
    let mut with_app = false;
    let mut dir = root().join(".sandbox/vm");
    let mut options = options.iter();
    while let Some(o) = options.next() {
        match o.as_str() {
            "--app" => with_app = true,
            "--dir" => dir = PathBuf::from(options.next().ok_or_else(|| Failure("--dir needs a folder.".into()))?),
            other => return Err(Failure(format!("unexpected argument \"{other}\".\nusage: {USAGE}"))),
        }
    }
    tart_ready()?;
    if !vm_exists(IMAGE)? {
        return Err(Failure(format!("no {IMAGE} VM: the user builds it once with `cargo xtask vm image`.")));
    }
    std::fs::create_dir_all(&dir)?;
    let dir = dir.canonicalize()?;
    // Built before taking the slot: the VM is held only while it runs.
    if with_app {
        install_app::signed_bundle(None, &dir, install_app::Signer::AdHoc)?;
    }

    let start = Instant::now();
    let _slot = vm_slot()?;
    if start.elapsed() > Duration::from_secs(1) {
        eprintln!("vm: slot free after {:.0} s", start.elapsed().as_secs_f64());
    }
    // Holding the only slot: any clone left is from a run that was killed.
    for stale in vm_names()?.into_iter().filter(|n| n.starts_with("greffier-run-")) {
        let _ = run_unchecked("tart", &["stop", &stale, "--timeout", "5"]);
        let _ = run_unchecked("tart", &["delete", &stale]);
    }
    let name = format!("greffier-run-{}", std::process::id());
    step(&format!("Cloning {IMAGE} into {name}"));
    run("tart", &["clone", IMAGE, &name])?;
    let mut vm = Running::start(&name, Some(&dir)).inspect_err(|_| {
        let _ = run_unchecked("tart", &["delete", &name]);
    })?;
    vm.delete_on_drop = true;
    if with_app {
        step("Installing Greffier.app in the VM's /Applications");
        vm.exec(&["/bin/zsh", "-lc", &format!("ditto '{GUEST_WORK}/Greffier.app' /Applications/Greffier.app && rm -rf '{GUEST_WORK}/Greffier.app'")])?;
    }
    let mut allow = Command::new("tart").args(["exec", &name, "/bin/zsh", "-c", ALLOW_CAPTURE_LOOP]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok();
    step(&format!("Running in the VM, in {GUEST_WORK} ({})", dir.display()));
    let script = format!("cd '{GUEST_WORK}' && {}", command.iter().map(|a| shell_quote(a)).collect::<Vec<_>>().join(" "));
    let status = vm.exec_status(&["/bin/zsh", "-lc", &script]);
    if let Some(allow) = allow.as_mut() {
        let _ = allow.kill();
        let _ = allow.wait();
    }
    let status = status?;
    drop(vm);
    std::process::exit(status.code().unwrap_or(1));
}

/// `arg` for a POSIX shell, in single quotes.
pub fn shell_quote(arg: &str) -> String {
    if !arg.is_empty() && arg.chars().all(|c| c.is_ascii_alphanumeric() || "-_./=:@%+,".contains(c)) {
        return arg.to_string();
    }
    format!("'{}'", arg.replace('\'', r"'\''"))
}

/// Takes the Mac's VM slot (waits for it), shared with every worktree and agent.
fn vm_slot() -> Result<std::fs::File> {
    let folder = greffier_core::settings::real_home().join("Library/Caches/greffier-agents");
    std::fs::create_dir_all(&folder)?;
    Ok(engines::take_named_slot(&folder, "vm", SLOTS)?.1)
}

fn tart_ready() -> Result<()> {
    match run_unchecked("tart", &["--version"]) {
        Ok(o) if o.status.success() => Ok(()),
        _ => Err(Failure("tart is not installed: `brew install openai/tools/tart` (the user's one-time setup).".into())),
    }
}

fn vm_exists(name: &str) -> Result<bool> {
    Ok(vm_names()?.iter().any(|n| n == name))
}

fn vm_names() -> Result<Vec<String>> {
    let output = run("tart", &["list", "--quiet"])?;
    Ok(String::from_utf8_lossy(&output.stdout).lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
}

/// A VM started by `tart run`, stopped (and deleted, for a clone) when dropped.
struct Running {
    name: String,
    process: Option<Child>,
    delete_on_drop: bool,
}

impl Running {
    /// Starts `name` without a window nor the host's audio, sharing `dir`, and waits for its guest
    /// agent.
    fn start(name: &str, dir: Option<&Path>) -> Result<Running> {
        step(&format!("Starting {name}"));
        let mut command = Command::new("tart");
        command.args(["run", name, "--no-graphics", "--no-audio"]);
        if let Some(dir) = dir {
            command.arg(format!("--dir=work:{}", dir.display()));
        }
        let process = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| Failure(format!("tart run could not be started: {e}")))?;
        let mut vm = Running { name: name.to_string(), process: Some(process), delete_on_drop: false };
        let deadline = Instant::now() + Duration::from_secs(240);
        loop {
            if run_unchecked("tart", &["exec", name, "true"]).is_ok_and(|o| o.status.success()) {
                break;
            }
            if let Some(Ok(Some(status))) = vm.process.as_mut().map(Child::try_wait) {
                return Err(Failure(format!("tart run stopped ({status}) before the VM was ready.")));
            }
            if Instant::now() > deadline {
                return Err(Failure(format!("{name} did not answer within 4 minutes.")));
            }
            std::thread::sleep(Duration::from_secs(2));
        }
        Ok(vm)
    }

    /// Runs `command` in the guest; fails if it fails.
    fn exec(&mut self, command: &[&str]) -> Result<()> {
        let status = self.exec_status(command)?;
        if status.success() { Ok(()) } else { Err(Failure(format!("in the VM, `{}` failed ({status}).", command.join(" ")))) }
    }

    /// Runs `command` in the guest, its output on ours.
    fn exec_status(&mut self, command: &[&str]) -> Result<std::process::ExitStatus> {
        Command::new("tart").arg("exec").arg(&self.name).args(command).status().map_err(|e| Failure(format!("tart exec could not be started: {e}")))
    }

    /// Shuts the guest down from inside, so that what was installed reaches the disk (`tart stop`
    /// cuts it off after its timeout), and waits for the VM to end.
    fn shut_down(&mut self) -> Result<()> {
        let _ = run_unchecked("tart", &["exec", &self.name, "/bin/zsh", "-c", "/bin/sync; sudo /sbin/shutdown -h now"]);
        let deadline = Instant::now() + Duration::from_secs(180);
        while let Some(process) = self.process.as_mut() {
            if let Ok(Some(_)) = process.try_wait() {
                self.process = None;
                return Ok(());
            }
            if Instant::now() > deadline {
                self.stop();
                return Err(Failure(format!("{} did not shut down within 3 minutes.", self.name)));
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        Ok(())
    }

    fn stop(&mut self) {
        if let Some(mut process) = self.process.take() {
            let _ = run_unchecked("tart", &["stop", &self.name, "--timeout", "30"]);
            let _ = process.wait();
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
        if self.delete_on_drop {
            let _ = run_unchecked("tart", &["delete", &self.name]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_quoted_for_the_guest_shell() {
        assert_eq!(shell_quote("osascript"), "osascript");
        assert_eq!(shell_quote("shots/a.png"), "shots/a.png");
        assert_eq!(shell_quote("two words"), "'two words'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(shell_quote(""), "''");
    }

    #[test]
    fn the_grant_script_names_the_bundle_for_each_capture_permission() {
        let script = grant_script("io.example.app");
        for service in ["kTCCServiceScreenCapture", "kTCCServiceAudioCapture", "kTCCServiceMicrophone"] {
            assert!(script.contains(&format!("('{service}', 'io.example.app', 0, 2, 0, 1, NULL, 'UNUSED')")), "{service}");
        }
    }
}
