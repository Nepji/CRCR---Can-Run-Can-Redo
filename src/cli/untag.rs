use crate::cli::out::Out;
use crate::cli::tag::edit::{self, Session, access_exists, failed, full, none, owner, refused};
use crate::error::Result;
use crate::names::encode_path;
use crate::policy::unit;
use crate::store::grants::{self, Grant};
use serde_json::json;
use std::path::Path;

pub fn run(folder: &Path, names: &[String], out: &mut Out) -> Result<u8> {
    let (folder, root) = edit::named(folder)?;
    let Some(root) = root else {
        return without_sandbox(&folder, names, out);
    };
    let mut session = Session::open(root)?;
    let root = &session.root;
    let all = if takes_access(names) {
        session.grants.clone()?
    } else {
        vec![]
    };
    let text = encode_path(&folder);
    let at = session.find(&folder);
    let own = match at {
        Some(at) => unit::grants_of(root, &root.tags.entries[at], &all)?,
        None => vec![],
    };
    let mut gone: Vec<Grant> = own.into_iter().cloned().collect();
    for grant in all.iter().filter(|grant| grant.folder == text) {
        match owner(root, grant)? {
            // Nobody else could remove it.
            None => gone.push(grant.clone()),
            Some(other) if at.is_none() => return Err(access_exists(&other, grant)),
            Some(_) => {}
        }
    }
    if at.is_none() && gone.is_empty() {
        let args = vec![("folder", text), ("parents", parents(&session, &folder))];
        return Err(refused("not_listed", args));
    }
    let mut taken = Vec::new();
    let mut lost = None;
    if let Some(at) = at {
        let entry = &root.tags.entries[at];
        let (away, keep): (Vec<String>, Vec<String>) = entry
            .tags
            .iter()
            .cloned()
            .partition(|tag| names.is_empty() || names.contains(tag));
        taken = away;
        if keep.is_empty() && entry.path != "." && unit::open_entry(root, entry)?.is_none() {
            lost = Some(root.path.join(".crcr/units").join(&entry.id));
            session.hold(Some(&folder))?;
            session.root.tags.entries.remove(at);
        } else {
            session.root.tags.entries[at].tags = keep;
        }
    }
    let tags_change = lost.is_some() || !taken.is_empty();
    if !gone.is_empty() {
        // Programs that run with the access would keep it.
        session.hold(None)?;
        let left = all.into_iter().filter(|grant| !gone.contains(grant));
        session.grants = Ok(left.collect());
        taken.push("allow-path".into());
    }
    if tags_change || !gone.is_empty() {
        session.settle()?;
        // First: a stop in between must leave less access, not more.
        if !gone.is_empty() {
            grants::change(|now| now.retain(|grant| !gone.contains(grant)))?;
        }
        if tags_change {
            let first = gone.is_empty();
            session
                .save()
                .map_err(|error| if first { error } else { failed(error) })?;
        }
        session.remember();
    }
    match lost {
        Some(saved) => {
            let args = vec![("folder", text), ("path", encode_path(&saved))];
            session.finish(out, "untag", "untag_lost", args)
        }
        None => {
            let args = vec![("folder", text), ("tags", joined(taken))];
            session.finish(out, "untag", "untag_done", args)
        }
    }
}

fn takes_access(names: &[String]) -> bool {
    names.is_empty() || names.iter().any(|name| name == "allow-path")
}

fn joined(names: Vec<String>) -> String {
    if names.is_empty() {
        none()
    } else {
        names.join(", ")
    }
}

/// The listed folders above it that have tags, outermost first.
fn parents(session: &Session, folder: &Path) -> String {
    let entries = session.root.tags.entries.iter();
    let entries = entries.filter(|entry| !entry.tags.is_empty());
    let mut above: Vec<_> = entries.map(|entry| full(&session.root, entry)).collect();
    above.retain(|path| folder.starts_with(path));
    above.sort();
    joined(above.iter().map(|path| encode_path(path)).collect())
}

/// The sandbox was renamed or deleted and only the grant is left; no root to lock.
fn without_sandbox(folder: &Path, names: &[String], out: &mut Out) -> Result<u8> {
    let text = encode_path(folder);
    let here = |grant: &Grant| grant.folder == text;
    if !takes_access(names) || !grants::load()?.iter().any(here) {
        return Err(refused("not_in_sandbox", vec![]));
    }
    grants::change(|now| now.retain(|grant| !here(grant)))?;
    let args = vec![("folder", text), ("tags", "allow-path".into())];
    out.line("untag_done", &args);
    out.result("untag", json!({}));
    Ok(0)
}

#[cfg(test)]
mod tests;
