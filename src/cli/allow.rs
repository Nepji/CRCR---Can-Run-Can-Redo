use crate::cli::out::Out;
use crate::cli::tag::edit::{self, access_exists, failed, owner};
use crate::error::Result;
use crate::names::encode_path;
use crate::policy::forbidden::{self, Purpose};
use crate::policy::unit::{self, Root};
use crate::store::grants::{self, Grant, Mode};
use crate::store::known;
use crate::store::tags::Entry;
use std::path::Path;

/// The only place that makes a grant.
pub fn run(folder: &Path, path: &Path, rw: bool, out: &mut Out) -> Result<u8> {
    let (folder, mut session) = edit::existing(folder)?;
    let all = session.grants.clone()?;
    unit::check(&session.root, &all)?;
    let (purpose, mode, shown) = if rw {
        (Purpose::Write, Mode::Rw, "mode_rw")
    } else {
        (Purpose::Read, Mode::Ro, "mode_ro")
    };
    let target = forbidden::check(path, purpose, Some(&session.root.path))?;
    let text = encode_path(&folder);
    let target = encode_path(&target);
    let place = [("folder", text.clone()), ("path", target.clone())];
    let shown = crate::texts::text(crate::texts::lang(), shown, &vec![]);
    let mut args = place.to_vec();
    args.push(("mode", shown));

    let at = session.find(&folder);
    let own = at.map(|at| session.root.tags.entries[at].clone());
    if let Some(entry) = &own
        && let Some(old) = valid(&session.root, &folder, entry, &all)?
    {
        if (&old.path, old.mode) == (&target, mode) {
            return session.finish(out, "allow", "allow_done", args);
        }
        return Err(access_exists(&folder, &old));
    }
    // It goes with a folder that was moved away; two grants for one path would break the file.
    let foreign = |grant: &&Grant| {
        grant.folder == text && own.as_ref().is_none_or(|entry| entry.id != grant.id)
    };
    if let Some(grant) = all.iter().find(foreign)
        && let Some(other) = owner(&session.root, grant)?
        && other != folder
    {
        return Err(access_exists(&other, grant));
    }

    session.hold(None)?;
    let former = session.root.tags.clone();
    session.warn("access_warning", place.to_vec());
    let at = session.add(&folder)?;
    let entry = session.root.tags.entries[at].clone();
    let new = Grant {
        folder: text,
        id: entry.id.clone(),
        ino: entry.ino.clone(),
        btime: entry.btime.clone(),
        fsid: entry.fsid.clone(),
        flag: "allow-path".into(),
        path: target,
        mode,
    };
    let mut after = all;
    replace(&session.root, &folder, &entry, &new, &mut after)?;
    session.grants = Ok(after);
    session.settle()?;
    known::add(&session.root.path)?;
    // Before the grant: one without an entry blocks the sandbox.
    if own.is_none() {
        session.save()?;
    }
    let mut done = Ok(());
    // Judged again: `access.toml` may have changed since it was read.
    let change = |now: &mut Vec<Grant>| done = replace(&session.root, &folder, &entry, &new, now);
    let written = grants::change(change).and(done);
    if let Err(error) = written {
        if own.is_none() {
            session.root.tags = former;
            if session.save().is_err() {
                return Err(failed(error));
            }
        }
        return Err(error);
    }
    session.finish(out, "allow", "allow_done", args)
}

fn valid(root: &Root, folder: &Path, entry: &Entry, all: &[Grant]) -> Result<Option<Grant>> {
    let unit = unit::unit(root, folder, all)?;
    Ok(unit.access.filter(|_| unit.id == entry.id))
}

/// Takes the old grants of the entry away and adds the new one.
fn replace(
    root: &Root,
    folder: &Path,
    entry: &Entry,
    new: &Grant,
    all: &mut Vec<Grant>,
) -> Result<()> {
    if let Some(old) = valid(root, folder, entry, all)? {
        return Err(access_exists(folder, &old));
    }
    let old = unit::grants_of(root, entry, all)?.into_iter().cloned();
    let old: Vec<Grant> = old.collect();
    all.retain(|grant| !old.contains(grant));
    all.push(new.clone());
    Ok(())
}

#[cfg(test)]
mod tests;
