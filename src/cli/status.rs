pub(super) mod keepers;

use crate::cli::out::Out;
use crate::cli::tag::edit::{decoded, full, named, none, refused};
use crate::error::{Args, Error, Result};
use crate::names::{encode_path, show};
use crate::policy::unit::{self, Root, Unit};
use crate::store::grants::{self, Grant, Mode};
use crate::store::known;
use crate::store::tags::{Entry, Limit};
use crate::texts;
use serde_json::{Value, json};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

pub fn run(folder: Option<&Path>, out: &mut Out) -> Result<u8> {
    let mut found: Vec<(PathBuf, Result<Root>)> = Vec::new();
    match folder.map(named) {
        Some(Ok((_, Some(root)))) => found.push((root.path.clone(), Ok(root))),
        Some(Ok((_, None))) => return Err(refused("not_in_sandbox", vec![])),
        Some(Err(error)) if matches!(error.code, "tags_missing" | "tags_invalid") => {
            let root = error.args.iter().find(|(place, _)| *place == "root");
            let root = root.map(|(_, root)| decoded(root)).unwrap_or_default();
            found.push((root, Err(error)));
        }
        Some(Err(error)) => return Err(error),
        None => {
            for path in known::load()? {
                let root = unit::find_root(&path).and_then(|root| {
                    // The answer may be a sandbox further up.
                    let own = root.path == path;
                    own.then_some(root)
                        .ok_or_else(|| refused("not_in_sandbox", vec![]))
                });
                found.push((path, root));
            }
        }
    }
    if found.is_empty() {
        out.line("status_none", &vec![]);
    }
    let grants = grants::load();
    let mut roots = Vec::new();
    for (path, root) in found {
        say(out, "", "label_sandbox", &shown(&path));
        let (problem, rows) = match &root {
            Err(error) => (Some(error.clone()), vec![]),
            Ok(root) => {
                let all = grants.as_deref().unwrap_or_default();
                let entries = root.tags.entries.iter();
                let mut rows: Vec<Row> = entries.map(|entry| Row::new(root, entry, all)).collect();
                if let Some(answers) = keepers::by_unit(root) {
                    for row in &mut rows {
                        let answer = answers.get(&row.entry.id);
                        row.running = answer.map_or_else(|| Some(vec![]), Clone::clone);
                    }
                }
                let checked = grants.clone().and_then(|all| unit::check(root, &all));
                (checked.err(), rows)
            }
        };
        let new = |error: &&Error| {
            let mut own = rows.iter().filter_map(|row| row.problem.as_ref());
            !own.any(|own| own == *error)
        };
        if let Some(error) = problem.as_ref().filter(new) {
            say(out, "  ", "label_problem", &told(error));
        }
        for row in &rows {
            row.print(out, "");
        }
        for warning in rows
            .iter()
            .flat_map(|row| &row.unit)
            .flat_map(|u| &u.warnings)
        {
            out.warning(warning);
        }
        let units: Vec<Value> = rows.iter().map(Row::json).collect();
        let problem = problem.map(|error| error.code);
        roots.push(json!({ "root": encode_path(&path), "problem": problem, "units": units }));
    }
    out.result("status", json!({ "roots": roots }));
    Ok(0)
}

fn text(code: &str, args: &Args) -> String {
    texts::text(texts::lang(), code, args)
}

fn told(error: &Error) -> String {
    let detail = error.detail.as_ref();
    let detail = detail.map_or_else(String::new, |d| format!(" ({})", show(d.as_bytes())));
    text(error.code, &error.args) + &detail
}

fn shown(path: &Path) -> String {
    show(path.as_os_str().as_bytes())
}

/// `value` is safe to print.
fn say(out: &mut Out, indent: &str, label: &str, value: &str) {
    out.plain(&format!("{indent}{}: {value}", text(label, &vec![])));
}

fn list(parts: Vec<String>) -> String {
    if parts.is_empty() {
        none()
    } else {
        parts.join(", ")
    }
}

/// What applies to one listed folder.
pub(super) struct Row {
    entry: Entry,
    unit: Result<Unit>,
    pub problem: Option<Error>,
    /// Names in `%XX` form; None: not known.
    running: Option<Vec<String>>,
}

impl Row {
    pub fn new(root: &Root, entry: &Entry, grants: &[Grant]) -> Row {
        let folder = full(root, entry);
        let unit = unit::unit(root, &folder, grants);
        let problem = match unit::open_entry(root, entry) {
            Err(error) => Some(error),
            Ok(Some(_)) => unit.as_ref().err().cloned(),
            Ok(None) => {
                let args = vec![
                    ("folder", encode_path(&folder)),
                    ("root", encode_path(&root.path)),
                ];
                Some(refused("tags_lost", args))
            }
        };
        Row {
            entry: entry.clone(),
            unit,
            problem,
            running: None,
        }
    }

    pub fn json(&self) -> Value {
        let unit = self.unit.as_ref().ok();
        let limits = unit.map(|unit| {
            let limits = unit.limits.iter().map(|active| {
                json!({ "name": active.limit, "from": encode_path(&active.from), "via": active.via })
            });
            limits.collect::<Vec<_>>()
        });
        let access = unit.and_then(|unit| unit.access.as_ref()).map(|grant| {
            let inside = unit::inside(&decoded(&grant.path));
            json!({ "path": grant.path, "mode": grant.mode, "inside": encode_path(Path::new(&inside)) })
        });
        json!({
            "folder": self.entry.path,
            "tags": self.entry.tags,
            "limits": limits,
            "access": access,
            "engine": self.engine(),
            "running": self.running,
            "problem": self.problem.as_ref().map(|error| error.code),
        })
    }

    fn engine(&self) -> Option<&String> {
        let own = self.entry.engine_windows.as_ref();
        self.unit
            .as_ref()
            .map_or(own, |u| u.engine_windows.as_ref())
    }

    /// `mark` stands behind the folder.
    pub fn print(&self, out: &mut Out, mark: &str) {
        let folder = shown(&decoded(&self.entry.path));
        say(out, "  ", "label_folder", &format!("{folder}{mark}"));
        let mut line = |label, value: &str| say(out, "    ", label, value);
        let tags = self.entry.tags.iter().map(|tag| show(tag.as_bytes()));
        line("label_tags", &list(tags.collect()));
        if let Ok(unit) = &self.unit {
            let limits = unit.limits.iter().map(|active| {
                let limit = match active.limit {
                    Limit::NoNet => "limit_no_net",
                    Limit::NoShare => "limit_no_share",
                };
                let mut args = vec![("folder", encode_path(&active.from))];
                let from = match &active.via {
                    None => "limit_from",
                    Some(tag) => {
                        args.push(("tag", tag.clone()));
                        "limit_via"
                    }
                };
                format!("{} ({})", text(limit, &vec![]), text(from, &args))
            });
            line("label_limits", &list(limits.collect()));
            let access = unit.access.as_ref().map(|grant| {
                let path = decoded(&grant.path);
                let mode = match grant.mode {
                    Mode::Ro => "mode_ro",
                    Mode::Rw => "mode_rw",
                };
                let inside = show(unit::inside(&path).as_bytes());
                format!("{} ({}) -> {inside}", shown(&path), text(mode, &vec![]))
            });
            line("label_access", &list(access.into_iter().collect()));
        }
        let engine = self.engine().map(|name| show(name.as_bytes()));
        line("label_engine", &list(engine.into_iter().collect()));
        let running = self.running.as_ref().map(|names| {
            let names = names
                .iter()
                .map(|name| show(decoded(name).as_os_str().as_bytes()));
            list(names.collect())
        });
        line("label_running", running.as_deref().unwrap_or("?"));
        if let Some(error) = &self.problem {
            line("label_problem", &told(error));
        }
    }
}

#[cfg(test)]
mod tests;
