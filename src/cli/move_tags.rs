use crate::cli::out::Out;
use crate::cli::status::Row;
use crate::cli::tag::edit::{self, Session, fits, full, guard, look, named, refused, same};
use crate::error::{Error, Result, Warning};
use crate::names::{encode_path, show};
use crate::policy::unit::{self, Root};
use crate::store::grants::{self, Grant};
use crate::store::identity::Identity;
use crate::store::tags::Entry;
use serde_json::{Value, json};
use std::io::IsTerminal;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

fn move_refused(reason: &str) -> Error {
    refused("move_refused", vec![("reason", reason.into())])
}

pub fn one(old: &Path, new: &Path, out: &mut Out) -> Result<u8> {
    let not_listed = || move_refused("the old folder is not in the list of a sandbox");
    let (old, root) = named(old)?;
    let mut session = Session::open(root.ok_or_else(not_listed)?)?;
    let at = session.find(&old).ok_or_else(not_listed)?;
    let root = &session.root;
    let entry = &root.tags.entries[at];
    if entry.path == "." {
        return Err(move_refused("the old folder is the sandbox itself"));
    }
    if unit::open_entry(root, entry)?.is_some() {
        return Err(move_refused("the old folder is still in its place"));
    }
    let new = edit::folder(new)?;
    match unit::find_root(&new) {
        Ok(other) if other.path == root.path => {}
        Err(error) if error.code != "not_in_sandbox" => return Err(error),
        _ => return Err(move_refused("the new folder is not in the same sandbox")),
    }
    if new == root.path {
        return Err(move_refused("the new folder is the sandbox itself"));
    }
    if new != old && session.find(&new).is_some() {
        return Err(move_refused("the new folder has tags already"));
    }
    let grants = session.grants.clone()?;
    session.hold(None)?;
    let gone = || refused("not_found", vec![("path", encode_path(&new))]);
    let now = look(&session.root, &new)?.ok_or_else(gone)?;
    let mut moves = vec![(at, old.clone(), new.clone(), now)];
    moves.extend(below(&session, at, &old, &new)?);
    let mut done = Vec::new();
    let mut changes = Vec::new();
    for (at, from, to, now) in moves {
        let mut entry = bound(&session.root.tags.entries[at], now);
        entry.path = encode_path(to.strip_prefix(&session.root.path).unwrap_or(&to));
        changes.push((at, entry));
        let args = vec![("folder", encode_path(&from)), ("path", encode_path(&to))];
        done.push(("move_done", args));
    }
    check(&session.root, &changes, &grants)?;
    install(&mut session.root, &changes);
    fits(&session.root.path, &session.root.tags)?;
    let effects = effects(&session.root, &changes, &grants)?;
    write(&mut session, effects)?;
    session.close(out, &done);
    out.result("move-tags", json!({}));
    Ok(0)
}

type Move = (usize, PathBuf, PathBuf, Identity);

/// Lost entries below `old` whose folder is at the same place below `new`.
fn below(session: &Session, at: usize, old: &Path, new: &Path) -> Result<Vec<Move>> {
    let root = &session.root;
    let mut found = Vec::new();
    for (number, entry) in root.tags.entries.iter().enumerate() {
        let from = full(root, entry);
        let Ok(rest) = from.strip_prefix(old) else {
            continue;
        };
        let to = new.join(rest);
        if number == at || session.find(&to).is_some() {
            continue;
        }
        if let Some(now) = look(root, &to)?.filter(|now| same(now, entry)) {
            found.push((number, from, to, now));
        }
    }
    Ok(found)
}

/// An entry with its new content, by its place in the list.
type Change = (usize, Entry);

fn bound(entry: &Entry, now: Identity) -> Entry {
    Entry {
        ino: now.ino,
        btime: now.btime,
        fsid: now.fsid,
        ..entry.clone()
    }
}

/// Before `install`, so that the owner it names is the one that `untag` will find.
fn check(root: &Root, changes: &[Change], grants: &[Grant]) -> Result<()> {
    let mut changes = changes.iter();
    changes.try_for_each(|(_, entry)| guard(&full(root, entry), entry, grants, Some(root)))
}

fn install(root: &mut Root, changes: &[Change]) {
    for (at, entry) in changes {
        root.tags.entries[*at] = entry.clone();
    }
}

/// What the installed changes do to access: on again, or off with the grant left in the file.
fn effects(root: &Root, changes: &[Change], grants: &[Grant]) -> Result<Vec<Warning>> {
    let mut effects = Vec::new();
    for (_, entry) in changes {
        let folder = encode_path(&full(root, entry));
        // Not from `unit`: another problem of the entry must not hide it.
        let on = |grant: &&&Grant| {
            grant.folder == folder
                && (&grant.ino, &grant.btime, &grant.fsid)
                    == (&entry.ino, &entry.btime, &entry.fsid)
        };
        let own = unit::grants_of(root, entry, grants)?;
        let (code, grant) = match (own.iter().find(on), own.first()) {
            (Some(grant), _) => ("access_warning", grant),
            (None, Some(grant)) => ("access_dropped", grant),
            (None, None) => continue,
        };
        let args = vec![("folder", folder.clone()), ("path", grant.path.clone())];
        effects.push(Warning { code, args });
    }
    Ok(effects)
}

fn write(session: &mut Session, effects: Vec<Warning>) -> Result<()> {
    session.settle()?;
    session.save()?;
    session.remember();
    for warning in effects {
        session.warn(warning.code, warning.args);
    }
    Ok(())
}

/// The entries whose folder is there with another identity.
fn renewed(root: &Root) -> Result<Vec<Change>> {
    let mut changes = Vec::new();
    for (at, entry) in root.tags.entries.iter().enumerate() {
        if let Some(now) = look(root, &full(root, entry))?.filter(|now| !same(now, entry)) {
            changes.push((at, bound(entry, now)));
        }
    }
    Ok(changes)
}

pub fn copied(root: &Path, yes: bool, out: &mut Out) -> Result<u8> {
    let real = edit::folder(root)?;
    let mut root = unit::find_root(&real)?;
    if root.path != real {
        return Err(move_refused("this folder is not a sandbox itself"));
    }
    let grants = grants::load()?;
    let changes = renewed(&root)?;
    check(&root, &changes, &grants)?;
    let tags = root.tags.clone();
    install(&mut root, &changes);
    let effects = effects(&root, &changes, &grants)?;
    let on = |warning: &Warning| warning.code == "access_warning";
    let (on, off): (Vec<_>, Vec<_>) = effects.into_iter().partition(on);
    print(&root, &changes, &grants, &on, out);
    if changes.is_empty() || !yes && !ask(out)? {
        out.line("move_cancelled", &vec![]);
        return Ok(0);
    }
    let mut session = Session::open(root)?;
    session.hold(None)?;
    let same = session.root.tags == tags && session.grants.clone()? == grants;
    if !same || renewed(&session.root)? != changes {
        return Err(move_refused("something changed since the list was shown"));
    }
    install(&mut session.root, &changes);
    write(&mut session, off)?;
    let text = encode_path(&real);
    session.close(
        out,
        &[("move_done", vec![("folder", text.clone()), ("path", text)])],
    );
    Ok(0)
}

/// The list of `status` as it will be; `root` has the changes already.
fn print(root: &Root, changes: &[Change], grants: &[Grant], on: &[Warning], out: &mut Out) {
    let ok = crate::texts::text(crate::texts::lang(), "state_ok", &vec![]);
    let mut units: Vec<Value> = Vec::new();
    for (at, entry) in root.tags.entries.iter().enumerate() {
        let row = Row::new(root, entry, grants);
        let bind = changes.iter().any(|(changed, _)| *changed == at);
        let mut unit = row.json();
        unit["bind"] = bind.into();
        units.push(unit);
        let mark = if bind {
            let to = full(root, entry);
            format!(" -> {}", show(to.as_os_str().as_bytes()))
        } else if row.problem.is_none() {
            format!(" ({ok})")
        } else {
            String::new()
        };
        row.print(out, &mark);
    }
    for warning in on {
        out.warning(warning);
    }
    out.result("move-tags", json!({ "units": units }));
}

/// Without a lock: the answer can take long.
fn ask(out: &mut Out) -> Result<bool> {
    let stdin = std::io::stdin();
    if out.json() || !stdin.is_terminal() || !std::io::stderr().is_terminal() {
        return Err(refused("move_yes", vec![]));
    }
    out.warning(&Warning {
        code: "move_question",
        args: vec![],
    });
    let mut answer = String::new();
    // An error is no answer, and no answer is "no".
    let _ = stdin.read_line(&mut answer);
    Ok(matches!(answer.trim(), "y" | "yes"))
}

#[cfg(test)]
mod tests;
