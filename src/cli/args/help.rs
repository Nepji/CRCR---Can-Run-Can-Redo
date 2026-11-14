//! The option tables, the split line and the usage errors.
use crate::error::{Error, Kind, Result};
use crate::names;
use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

/// Name, help key, options besides `--json`, `--help` and `--version`.
pub(super) type Spec = (&'static str, &'static str, &'static [&'static str]);
pub(super) const COMMANDS: [Spec; 15] = [
    ("init", "help_init", &[]),
    ("tag", "help_tag", &["define", "undefine", "in"]),
    ("untag", "help_untag", &[]),
    ("allow", "help_allow", &["rw"]),
    ("engine", "help_engine", &["list"]),
    (
        "run",
        "help_run",
        &["engine", "once", "plan", "from-handler", "expect"],
    ),
    ("open", "help_open", &["plan"]),
    ("take-out", "help_take_out", &["to", "home", "proton-home"]),
    ("status", "help_status", &[]),
    ("stop", "help_stop", &["all", "now"]),
    ("move-tags", "help_move_tags", &["copied", "yes"]),
    ("doctor", "help_doctor", &["exe-handler"]),
    ("__keeper", "", &[]),
    ("__stage", "", &[]),
    ("__inside", "", &["probe"]),
];
pub(super) const FLAGS: [&str; 11] = [
    "json", "help", "version", "rw", "once", "plan", "all", "now", "yes", "list", "probe",
];
/// Options that take a value, with the name of that value.
pub(super) const VALUES: [(&str, &str); 11] = [
    ("define", "NAME"),
    ("undefine", "NAME"),
    ("in", "FOLDER"),
    ("to", "FOLDER"),
    ("home", "FOLDER"),
    ("proton-home", "FOLDER"),
    ("engine", "ENGINE"),
    ("copied", "ROOT"),
    ("exe-handler", "on|off"),
    ("from-handler", "FILE"),
    ("expect", "PLAN"),
];

pub(super) fn usage(code: &'static str, args: crate::error::Args) -> Error {
    Error::new(Kind::Usage, code, args)
}

pub(super) fn shown(value: &OsStr) -> String {
    value
        .to_str()
        .map_or_else(|| names::show(value.as_bytes()), String::from)
}

/// The command line, split but not yet checked against its command.
pub(super) struct Line {
    pub(super) command: &'static str,
    /// For a flag the `=value` it must not have; else the value, None if it is missing.
    pub(super) options: Vec<(&'static str, Option<OsString>)>,
    pub(super) values: VecDeque<OsString>,
}

impl Line {
    pub(super) fn has(&self, name: &str) -> bool {
        self.options.iter().any(|o| o.0 == name)
    }

    pub(super) fn missing(&self, what: &str) -> Error {
        let args = vec![("what", what.into()), ("command", self.command.into())];
        usage("usage_missing", args)
    }

    pub(super) fn bad(&self, value: &OsStr, name: &str) -> Error {
        let args = vec![
            ("value", shown(value)),
            ("name", name.into()),
            ("command", self.command.into()),
        ];
        usage("usage_value", args)
    }

    pub(super) fn conflict(&self, name: &str, other: &str) -> Error {
        let args = vec![
            ("name", name.into()),
            ("other", other.into()),
            ("command", self.command.into()),
        ];
        usage("usage_conflict", args)
    }

    /// The value of an option; the last one counts.
    pub(super) fn option(&self, name: &str) -> Result<Option<OsString>> {
        let Some((_, value)) = self.options.iter().rev().find(|o| o.0 == name) else {
            return Ok(None);
        };
        match value {
            Some(value) if !value.is_empty() => Ok(Some(value.clone())),
            _ => {
                let what = VALUES.iter().find(|v| v.0 == name).map_or("", |v| v.1);
                Err(self.missing(what))
            }
        }
    }

    pub(super) fn path(&self, name: &str) -> Result<Option<PathBuf>> {
        Ok(self.option(name)?.map(PathBuf::from))
    }

    pub(super) fn next(&mut self, what: &str) -> Result<OsString> {
        match self.values.pop_front() {
            Some(value) if !value.is_empty() => Ok(value),
            _ => Err(self.missing(what)),
        }
    }

    pub(super) fn file(&mut self, what: &str) -> Result<PathBuf> {
        self.next(what).map(PathBuf::from)
    }

    pub(super) fn optional(&mut self, what: &str) -> Result<Option<PathBuf>> {
        if self.values.is_empty() {
            return Ok(None);
        }
        self.file(what).map(Some)
    }

    pub(super) fn text(&self, value: OsString, name: &str) -> Result<String> {
        value.into_string().map_err(|value| self.bad(&value, name))
    }

    pub(super) fn texts(&mut self, what: &str) -> Result<Vec<String>> {
        let mut texts = Vec::new();
        while !self.values.is_empty() {
            let value = self.next(what)?;
            texts.push(self.text(value, what)?);
        }
        Ok(texts)
    }

    pub(super) fn engine(&self, value: OsString, name: &str) -> Result<String> {
        let engine = self.text(value, name)?;
        let proton = engine.strip_prefix("proton:");
        if engine == "wine"
            || engine == "proton"
            || proton.is_some_and(|n| !n.is_empty() && !n.contains('/'))
        {
            Ok(engine)
        } else {
            Err(self.bad(OsStr::new(&engine), name))
        }
    }

    pub(super) fn check_options(&self, allowed: &[&str]) -> Result<()> {
        for (name, value) in &self.options {
            let option = format!("--{name}");
            if !["json", "help", "version"].contains(name) && !allowed.contains(name) {
                let args = vec![("name", option), ("command", self.command.into())];
                return Err(usage("usage_option", args));
            }
            if let (true, Some(value)) = (FLAGS.contains(name), value) {
                return Err(self.bad(value, &option));
            }
        }
        Ok(())
    }
}
