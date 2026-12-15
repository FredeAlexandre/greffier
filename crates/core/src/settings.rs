//! The app's settings that survive a restart, in its folder
//! (`~/Library/Application Support/Greffier/settings.json`): the recordings folder, the global
//! shortcut, the sources, automatic start of processing, the agent's context folders and which of
//! the sidebar's sections are collapsed.
//! Nothing is written into the recordings folder itself. Unknown keys in the file are kept (a
//! setting from a newer version survives a round trip through this one).
//!
//! It is also the only place that knows where the home folder, the app's folder and the
//! recordings folder are, so that the app and the command line agree on them. Two variables
//! replace them for a single launch, without touching the settings (trials on a copy, tests):
//! `GREFFIER_APP_FOLDER` the app folder (and so the settings and caches in it),
//! `GREFFIER_FOLDER` the recordings folder.
//!
//! Only the installed app (an app bundle in `/Applications` or `~/Applications`) lives in the
//! user's home. Every other build (`cargo run`, `cargo test`, `target/debug/…`, a copied binary or
//! bundle) lives in its worktree's sandbox, `<worktree>/.sandbox/home`: agents and tests run in
//! parallel on the user's Mac (docs/agents/isolation.md). `GREFFIER_REAL_HOME=1` opts out.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde_json::{Value, json};

use crate::Settings;
use crate::adapters::Sources;

/// The home folder Greffier reads and writes: the sandbox's (see [`sandbox`]) or the user's.
pub fn home() -> PathBuf {
    sandbox().map(|s| s.join("home")).unwrap_or_else(real_home)
}

/// The user's real home folder (`$HOME`), sandbox or not: the `claude` CLI and the user's own
/// files live there.
pub fn real_home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

/// The worktree's sandbox (`<worktree>/.sandbox`), unless this process is the installed app or
/// `GREFFIER_REAL_HOME` is `1`.
pub fn sandbox() -> Option<PathBuf> {
    static SANDBOX: OnceLock<Option<PathBuf>> = OnceLock::new();
    SANDBOX
        .get_or_init(|| {
            if std::env::var_os("GREFFIER_REAL_HOME").is_some_and(|v| v == "1") {
                return None;
            }
            let exe = std::env::current_exe().ok()?;
            if installed(&exe, &real_home()) {
                return None;
            }
            // The worktree whose `target/` holds the executable, else the one it was built in.
            let built_in = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            Some(sandbox_of(&exe).unwrap_or_else(|| built_in.canonicalize().unwrap_or(built_in).join(".sandbox")))
        })
        .clone()
}

/// `exe` is the installed app: the executable of an app bundle in `/Applications` or
/// `<home>/Applications`.
pub fn installed(exe: &Path, home: &Path) -> bool {
    let in_bundle = exe.parent().is_some_and(|macos| macos.ends_with("Contents/MacOS")) && exe.ancestors().nth(3).is_some_and(|b| b.extension().is_some_and(|e| e == "app"));
    let bundle_folder = exe.ancestors().nth(4);
    in_bundle && bundle_folder.is_some_and(|f| f == Path::new("/Applications") || f == home.join("Applications"))
}

/// `<worktree>/.sandbox` when `exe` lies in `<worktree>/target/`, a cargo build of the repository
/// (the worktree holds a `Cargo.toml`).
pub fn sandbox_of(exe: &Path) -> Option<PathBuf> {
    let target = exe.ancestors().find(|a| a.file_name().is_some_and(|n| n == "target") && a.parent().is_some_and(|w| w.join("Cargo.toml").is_file()))?;
    Some(target.parent()?.join(".sandbox"))
}

/// The sandbox's app folder made usable: the heavy resources (`models`, `python`) are links to
/// the real app folder's, the lexicon a copy of the user's. Does nothing outside the sandbox;
/// returns the sandbox.
pub fn prepare_sandbox() -> std::io::Result<Option<PathBuf>> {
    let Some(sandbox) = sandbox() else { return Ok(None) };
    prepare_app_folder(&app_folder(), &real_home().join(APP_FOLDER))?;
    Ok(Some(sandbox))
}

/// Links `models` and `python` of `real` into `app` and copies its lexicon, leaving what `app`
/// already has.
pub fn prepare_app_folder(app: &Path, real: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(app)?;
    for shared in ["models", "python"] {
        let (from, to) = (real.join(shared), app.join(shared));
        if from.is_dir() && to.symlink_metadata().is_err() {
            std::os::unix::fs::symlink(&from, &to)?;
        }
    }
    let (from, to) = (real.join(LEXICON), app.join(LEXICON));
    if from.is_file() && !to.exists() {
        std::fs::copy(&from, &to)?;
    }
    Ok(())
}

/// The app's folder, relative to the home folder.
const APP_FOLDER: &str = "Library/Application Support/Greffier";

/// The user's lexicon, in the app's folder (see `lexicon::install`).
const LEXICON: &str = "lexique.md";

/// Replaces the app folder for a single launch.
pub const APP_FOLDER_VARIABLE: &str = "GREFFIER_APP_FOLDER";

/// Replaces the recordings folder for a single launch.
pub const FOLDER_VARIABLE: &str = "GREFFIER_FOLDER";

/// A variable naming a folder; empty counts as unset.
fn folder_variable(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The app's folder (models, private Python, lexicon, search cache, settings):
/// `GREFFIER_APP_FOLDER`, otherwise `~/Library/Application Support/Greffier`.
pub fn app_folder() -> PathBuf {
    app_folder_for(folder_variable(APP_FOLDER_VARIABLE), &home())
}

/// The app's folder: `replacement` if given, otherwise `<home>/Library/Application Support/Greffier`.
pub fn app_folder_for(replacement: Option<PathBuf>, home: &Path) -> PathBuf {
    replacement.unwrap_or_else(|| home.join(APP_FOLDER))
}

/// The recordings folder `GREFFIER_FOLDER` gives for this launch, if any.
pub fn replaced_recordings_folder() -> Option<PathBuf> {
    folder_variable(FOLDER_VARIABLE)
}

/// The recordings folder: `GREFFIER_FOLDER`, otherwise the one remembered in the app folder;
/// `None` until one is chosen. Writes nothing.
pub fn recordings_folder() -> Option<PathBuf> {
    recordings_folder_for(replaced_recordings_folder(), &app_folder())
}

/// The recordings folder: `replacement` if given, otherwise the one remembered in `app_folder`.
pub fn recordings_folder_for(replacement: Option<PathBuf>, app_folder: &Path) -> Option<PathBuf> {
    replacement.or_else(|| PersistedSettings::read(app_folder).recordings_folder)
}

/// The recordings folder suggested on first launch.
pub fn suggested_folder() -> PathBuf {
    home().join("Documents/Réunions")
}

/// The search cache, in the app's folder.
pub fn search_cache(app_folder: &Path) -> PathBuf {
    app_folder.join("search")
}

/// The default global capture shortcut (in Rune's format).
pub const DEFAULT_SHORTCUT: &str = "cmd+shift+r";

/// The recordings folder's key in the settings file. It keeps the name written before ADR 0008
/// named the whole a recording: every existing file has it, and an older Greffier still reads it.
const FOLDER_KEY: &str = "meetings_folder";

/// The settings kept from one launch to the next.
#[derive(Clone, Debug, PartialEq)]
pub struct PersistedSettings {
    /// The chosen recordings folder, if one was chosen.
    pub recordings_folder: Option<PathBuf>,
    /// The global capture shortcut ("cmd+shift+r"); empty: none.
    pub shortcut: String,
    pub process_on_stop: bool,
    pub sources: Sources,
    pub context_folders: Vec<PathBuf>,
    /// The sidebar's sections and months the user collapsed (`true`) or expanded (`false`), by
    /// the app's name for them (`earlier`, `2026-11`…); those absent keep their default.
    /// `"sidebar": {"collapsed": {…}}` in the file.
    pub sidebar_folds: BTreeMap<String, bool>,
}

impl Default for PersistedSettings {
    fn default() -> PersistedSettings {
        let r = Settings::default();
        PersistedSettings { recordings_folder: None, shortcut: DEFAULT_SHORTCUT.into(), process_on_stop: r.process_on_stop, sources: r.sources, context_folders: r.context_folders, sidebar_folds: BTreeMap::new() }
    }
}

fn file(app_folder: &Path) -> PathBuf {
    app_folder.join("settings.json")
}

/// The settings file as is; missing or unreadable: an empty object.
fn read_file(app_folder: &Path) -> Value {
    std::fs::read_to_string(file(app_folder)).ok().and_then(|j| serde_json::from_str::<Value>(&j).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}))
}

impl PersistedSettings {
    /// The settings kept in this app folder; whatever is missing (or everything, if the file is
    /// missing or unreadable) takes its default value. Writes nothing.
    pub fn read(app_folder: &Path) -> PersistedSettings {
        let v = read_file(app_folder);
        let d = PersistedSettings::default();
        let source = |name: &str, default: bool| v.get("sources").and_then(|s| s.get(name)).and_then(Value::as_bool).unwrap_or(default);
        PersistedSettings {
            recordings_folder: v.get(FOLDER_KEY).and_then(Value::as_str).map(PathBuf::from),
            shortcut: v.get("shortcut").and_then(Value::as_str).map_or(d.shortcut, str::to_string),
            process_on_stop: v.get("process_on_stop").and_then(Value::as_bool).unwrap_or(d.process_on_stop),
            sources: Sources { screen: source("screen", d.sources.screen), mac_audio: source("mac_audio", d.sources.mac_audio), micro: source("micro", d.sources.micro) },
            context_folders: v.get("context_folders").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(PathBuf::from).collect()).unwrap_or(d.context_folders),
            sidebar_folds: v
                .get("sidebar")
                .and_then(|s| s.get("collapsed"))
                .and_then(Value::as_object)
                .map(|o| o.iter().filter_map(|(k, v)| Some((k.clone(), v.as_bool()?))).collect())
                .unwrap_or_default(),
        }
    }

    /// Writes these settings into the app's folder (created if missing), keeping the keys this
    /// version does not know. Atomic write.
    pub fn remember(&self, app_folder: &Path) -> Result<(), String> {
        let mut v = read_file(app_folder);
        let path = |p: &Path| Value::String(p.to_string_lossy().into_owned());
        v[FOLDER_KEY] = self.recordings_folder.as_deref().map_or(Value::Null, path);
        v["shortcut"] = self.shortcut.clone().into();
        v["process_on_stop"] = self.process_on_stop.into();
        v["sources"] = json!({ "screen": self.sources.screen, "mac_audio": self.sources.mac_audio, "micro": self.sources.micro });
        v["context_folders"] = self.context_folders.iter().map(|d| path(d)).collect();
        if !v["sidebar"].is_object() {
            v["sidebar"] = json!({});
        }
        v["sidebar"]["collapsed"] = self.sidebar_folds.iter().map(|(k, c)| (k.clone(), Value::Bool(*c))).collect::<serde_json::Map<_, _>>().into();
        if self.recordings_folder.is_none()
            && let Some(o) = v.as_object_mut()
        {
            o.remove(FOLDER_KEY);
        }
        std::fs::create_dir_all(app_folder).map_err(|e| format!("{} : {e}", app_folder.display()))?;
        let mut text = serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?;
        text.push('\n');
        let f = file(app_folder);
        let temp = app_folder.join(".settings.json.greffier");
        std::fs::write(&temp, text).and_then(|()| std::fs::rename(&temp, &f)).map_err(|e| format!("{} : {e}", f.display()))
    }

    /// The core's settings with these applied (sources, processing start, context folders);
    /// lexicon and search cache do not change.
    pub fn apply(&self, settings: Settings) -> Settings {
        Settings { process_on_stop: self.process_on_stop, sources: self.sources, context_folders: self.context_folders.clone(), ..settings }
    }

    /// Takes the sources, processing start and context folders from the core's settings.
    pub fn take_from(&mut self, settings: &Settings) {
        self.process_on_stop = settings.process_on_stop;
        self.sources = settings.sources;
        self.context_folders = settings.context_folders.clone();
    }
}

/// Creates the recordings folder if it does not exist.
pub fn create_recordings_folder(folder: &Path) -> Result<(), String> {
    std::fs::create_dir_all(folder).map_err(|e| format!("{} : {e}", folder.display()))
}

/// Creates the recordings folder if it does not exist and remembers it for later launches.
pub fn choose_recordings_folder(app_folder: &Path, folder: &Path) -> Result<(), String> {
    create_recordings_folder(folder)?;
    let mut r = PersistedSettings::read(app_folder);
    r.recordings_folder = Some(folder.to_path_buf());
    r.remember(app_folder)
}
