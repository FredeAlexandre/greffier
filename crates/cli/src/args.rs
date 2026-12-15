//! Hand-written argument parsing: after the command, options and
//! positional arguments in any order, `--name value` or `--name=value`; after `--`, only
//! positional arguments (a text that starts with `-`).

use greffier_core::Kind;

use crate::{Failure, text};

/// A command's arguments once parsed.
pub(crate) struct Args {
    pub positionals: Vec<String>,
    flags: Vec<&'static str>,
    values: Vec<(&'static str, String)>,
}

/// Parses `args` (what follows the command) knowing the command's flags and the options that
/// take a value. `--help` and `-h` are always known.
pub(crate) fn parse(args: &[String], flags: &[&'static str], valued: &[&'static str]) -> Result<Args, Failure> {
    let mut parsed = Args { positionals: vec![], flags: vec![], values: vec![] };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--" {
            parsed.positionals.extend(it.cloned());
            break;
        }
        if !a.starts_with('-') || a.len() == 1 {
            parsed.positionals.push(a.clone());
            continue;
        }
        let (name, inline) = match a.split_once('=') {
            Some((n, v)) => (n, Some(v.to_string())),
            None => (a.as_str(), None),
        };
        if let Some(&f) = flags.iter().chain(&["--help", "-h"]).find(|f| **f == name) {
            if inline.is_some() {
                return Err(Failure::Usage(format!("{f} takes no value")));
            }
            parsed.flags.push(f);
        } else if let Some(&v) = valued.iter().find(|v| **v == name) {
            let value = inline.or_else(|| it.next().cloned()).ok_or_else(|| Failure::Usage(format!("{v} needs a value")))?;
            parsed.values.push((v, value));
        } else {
            return Err(Failure::Usage(format!("unknown option: {name}")));
        }
    }
    Ok(parsed)
}

impl Args {
    pub fn flag(&self, name: &str) -> bool {
        self.flags.contains(&name)
    }

    /// The option's value (the last one if given several times).
    pub fn value(&self, name: &str) -> Option<&str> {
        self.values.iter().rev().find(|(n, _)| *n == name).map(|(_, v)| v.as_str())
    }

    /// All the option's values, in order.
    pub fn values(&self, name: &str) -> Vec<&str> {
        self.values.iter().filter(|(n, _)| *n == name).map(|(_, v)| v.as_str()).collect()
    }

    /// `--kind meeting|session`, if given.
    pub fn kind(&self) -> Result<Option<Kind>, Failure> {
        self.value("--kind")
            .map(|v| Kind::ALL.into_iter().find(|k| text::kind_name(*k) == v).ok_or_else(|| Failure::Usage(format!("unknown kind: \"{v}\" (meeting or session)"))))
            .transpose()
    }

    pub fn help(&self) -> bool {
        self.flag("--help") || self.flag("-h")
    }

    /// Fails if there are more than `n` positional arguments.
    pub fn at_most(&self, n: usize) -> Result<(), Failure> {
        match self.positionals.get(n) {
            Some(extra) => Err(Failure::Usage(format!("extra argument: \"{extra}\""))),
            None => Ok(()),
        }
    }
}
