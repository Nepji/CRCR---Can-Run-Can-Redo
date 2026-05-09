//! Which programs run: what the keepers of a root answer.

use crate::cli::stop::units;
use crate::cli::tag::edit::decoded;
use crate::engines::on_c;
use crate::error::Result;
use crate::launch::keeper::{busy, client};
use crate::names::encode_path;
use crate::policy::unit::Root;
use crate::store::lock;
use std::collections::HashMap;
use std::fs::File;
use std::os::fd::{AsFd, BorrowedFd};
use std::path::Path;

/// By unit id, names in `%XX` form; a unit without a keeper is missing.
type Answers = Vec<(String, Result<Vec<String>>)>;

fn ask(runtime: BorrowedFd<'_>, root: &Path) -> Result<Answers> {
    let mut answers = Vec::new();
    // shortcut: one after the other, 2 s for each silent keeper, also under `lock`; ask at once if that hurts.
    for unit in units(runtime)? {
        match client::info(runtime, &unit, root) {
            Ok(None) => {}
            Ok(Some((_, programs))) => {
                let names = programs.iter().map(|program| name(program)).collect();
                answers.push((unit, Ok(names)));
            }
            Err(error) => answers.push((unit, Err(error))),
        }
    }
    Ok(answers)
}

/// The keeper names a program by its whole path; a user knows the file, or the path on drive C:.
fn name(program: &str) -> String {
    let path = decoded(program);
    if on_c(&path) {
        return program.into();
    }
    path.file_name()
        .map_or_else(|| program.into(), |name| encode_path(Path::new(name)))
}

/// For `status`, which takes no lock. None for all: nothing can be asked; for a unit: no answer.
pub(super) fn by_unit(root: &Root) -> Option<HashMap<String, Option<Vec<String>>>> {
    let runtime = File::open(lock::runtime(root.dir.as_fd()).ok()?).ok()?;
    let answers = ask(runtime.as_fd(), &root.path).ok()?.into_iter();
    Some(answers.map(|(unit, names)| (unit, names.ok())).collect())
}

/// The `{programs}` of a refusal; the caller holds the root's `lock`.
pub fn close_first(runtime: BorrowedFd<'_>, root: &Path) -> Result<String> {
    list(ask(runtime, root)?)
}

/// If no keeper names a program, the error of a silent one says more than a list could.
fn list(answers: Answers) -> Result<String> {
    if answers.is_empty() {
        // `running` is held, but by nobody who can be asked.
        return Ok("crcr".into());
    }
    let (mut names, mut silent) = (Vec::new(), None);
    for (_, answer) in answers {
        match answer {
            Ok(found) => names.extend(found),
            Err(error) => silent = silent.or(Some(error)),
        }
    }
    names.sort();
    names.dedup();
    if names.is_empty() {
        // All answered and nothing runs: a keeper that is ending.
        return Err(silent.unwrap_or_else(busy));
    }
    Ok(names.join(", "))
}

#[cfg(test)]
mod tests;
