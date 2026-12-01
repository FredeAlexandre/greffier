//! `cargo xtask bench [--only TEXT] [--upload]`: runs the benchmark scenarios (the `harness =
//! false` benches of the crates, see docs/agents/benchmarks.md), each printing its line as it
//! goes, and gathers their results (Bencher Metric Format JSON) into
//! `target/bench/<run>/results.json`.
//!
//! `--upload` sends them to the Bencher server for the current commit, with the `bencher` CLI. It
//! reads, like the CLI, `BENCHER_HOST` and `BENCHER_TESTBED` (this machine's name there; both
//! required), `BENCHER_PROJECT` (default `greffier`) and `BENCHER_API_KEY`, or else the API key
//! stored in the login keychain under "Greffier Bencher".
//!
//! The thresholds that raise an alert are set here, on `main` ([`THRESHOLDS`]); another branch
//! starts from `main`'s history and copies them. An alert makes the upload fail.

use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{Failure, Result, root, run, run_unchecked, step};

const KEYCHAIN_ITEM: &str = "Greffier Bencher";

/// When a result raises an alert, per measure (its `value` metric), against the last 30 results of
/// the same scenario and parameters: (measure, Bencher test, upper boundary).
/// - latency is noisy: a t-test, alert when it is slower with 99 % confidence;
/// - the heap and the allocations are nearly exact: alert past 10 % more than their mean.
const THRESHOLDS: &[(&str, &str, &str)] = &[("latency", "t_test", "0.99"), ("peak-heap", "percentage", "0.10"), ("allocations", "percentage", "0.10")];

pub fn main(args: &[String]) -> Result<()> {
    let mut only: Option<String> = None;
    let mut upload = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--only" => only = Some(args.next().ok_or_else(|| Failure("--only needs a text: the scenarios whose name contains it.".into()))?.clone()),
            "--upload" => upload = true,
            other => return Err(Failure(format!("unexpected argument \"{other}\" (--only TEXT, --upload)."))),
        }
    }
    // Checked before the (long) run.
    let destination = if upload { Some(Destination::from_env()?) } else { None };

    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let out = root().join("target/bench").join(stamp.to_string());
    std::fs::create_dir_all(&out)?;

    step("Benchmarks (cargo bench, release build)");
    let mut cargo = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    cargo.current_dir(root()).args(["bench", "--workspace", "--locked", "--bench", "*"]).env("GREFFIER_BENCH_OUT", &out);
    if let Some(o) = &only {
        cargo.env("GREFFIER_BENCH_ONLY", o);
    }
    let status = cargo.status().map_err(|e| Failure(format!("cargo could not be started: {e}")))?;
    if !status.success() {
        return Err(Failure("a benchmark failed (see above).".into()));
    }

    let results = merge(&out)?;
    if results.is_empty() {
        return Err(Failure(match &only {
            Some(o) => format!("no scenario's name contains \"{o}\"."),
            None => "no scenario ran.".into(),
        }));
    }
    let file = out.join("results.json");
    std::fs::write(&file, serde_json::to_string_pretty(&serde_json::Value::Object(results.clone())).map_err(|e| Failure(e.to_string()))?)?;
    println!();
    let measured: usize = results.values().map(|entries| entries.as_array().map_or(1, Vec::len)).sum();
    step(&format!("{measured} measure(s): {}", file.strip_prefix(root()).unwrap_or(&file).display()));

    if let Some(d) = destination {
        d.upload(&file)?;
    }
    Ok(())
}

/// The scenarios of every `<group>.json` written in `out`, in one BMF object.
fn merge(out: &std::path::Path) -> Result<serde_json::Map<String, serde_json::Value>> {
    let mut all = serde_json::Map::new();
    let mut files: Vec<_> = std::fs::read_dir(out)?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
    files.sort();
    for f in files {
        let read: serde_json::Value = serde_json::from_slice(&std::fs::read(&f)?).map_err(|e| Failure(format!("{}: {e}", f.display())))?;
        let serde_json::Value::Object(scenarios) = read else { return Err(Failure(format!("{}: not a BMF object.", f.display()))) };
        for (name, measures) in scenarios {
            if all.insert(name.clone(), measures).is_some() {
                return Err(Failure(format!("two scenarios are named \"{name}\".")));
            }
        }
    }
    Ok(all)
}

/// Where `--upload` sends the results.
struct Destination {
    key: String,
    branch: String,
    hash: String,
}

impl Destination {
    fn from_env() -> Result<Destination> {
        for variable in ["BENCHER_HOST", "BENCHER_TESTBED"] {
            if std::env::var_os(variable).is_none_or(|v| v.is_empty()) {
                return Err(Failure(format!(
                    "--upload needs {variable} (e.g. in your shell profile):\n    export BENCHER_HOST=http://<server>:<port>   # the Bencher API\n    export BENCHER_TESTBED=<this machine's name in Bencher>"
                )));
            }
        }
        run("bencher", &["--version"]).map_err(|_| Failure("--upload needs the `bencher` CLI on the PATH, at the server's version (github.com/bencherdev/bencher/releases).".into()))?;
        let key = match std::env::var("BENCHER_API_KEY") {
            Ok(k) if !k.is_empty() => k,
            _ => {
                let found = run_unchecked("security", &["find-generic-password", "-s", KEYCHAIN_ITEM, "-w"])?;
                if !found.status.success() {
                    return Err(Failure(format!(
                        "--upload needs a Bencher API key: BENCHER_API_KEY, or in the login keychain:\n    security add-generic-password -a \"$USER\" -s \"{KEYCHAIN_ITEM}\" -w"
                    )));
                }
                String::from_utf8_lossy(&found.stdout).trim().to_string()
            }
        };
        // The results belong to a commit: uncommitted changes would be measured under its hash.
        let changes = run("git", &["-C", &root().to_string_lossy(), "status", "--porcelain", "--untracked-files=no"])?;
        if !changes.stdout.is_empty() {
            return Err(Failure("--upload needs a clean working tree (results are filed under the current commit). Commit or stash, or run without --upload.".into()));
        }
        let git = |args: &[&str]| -> Result<String> { Ok(String::from_utf8_lossy(&run("git", &[&["-C", &root().to_string_lossy()], args].concat())?.stdout).trim().to_string()) };
        let branch = git(&["branch", "--show-current"])?;
        if branch.is_empty() {
            return Err(Failure("--upload needs a branch (detached HEAD).".into()));
        }
        Ok(Destination { key, branch, hash: git(&["rev-parse", "HEAD"])? })
    }

    fn upload(&self, file: &std::path::Path) -> Result<()> {
        step(&format!("Upload to Bencher ({}, {})", self.branch, &self.hash[..self.hash.len().min(10)]));
        let mut bencher = Command::new("bencher");
        bencher.args(["run", "--branch", &self.branch, "--hash", &self.hash, "--adapter", "json_v1", "--error-on-alert", "--file"]).arg(file).env("BENCHER_API_KEY", &self.key);
        if std::env::var_os("BENCHER_PROJECT").is_none() {
            bencher.env("BENCHER_PROJECT", "greffier");
        }
        if self.branch == "main" {
            // The thresholds are this file's: any other is removed.
            for (measure, test, upper) in THRESHOLDS {
                bencher.args(["--threshold-measure", measure, "--threshold-metric", "value", "--threshold-test", test, "--threshold-max-sample-size", "30", "--threshold-upper-boundary", upper]);
            }
            bencher.arg("--thresholds-reset");
        } else {
            // A new branch starts from main's history and thresholds.
            bencher.args(["--start-point", "main", "--start-point-hash"]).arg(crate::run("git", &["-C", &root().to_string_lossy(), "merge-base", "HEAD", "main"]).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())?).arg("--start-point-clone-thresholds");
        }
        let status = bencher.status().map_err(|e| Failure(format!("bencher could not be started: {e}")))?;
        if status.success() { Ok(()) } else { Err(Failure("bencher run failed (see above). After an alert, the results are saved all the same.".into())) }
    }
}
