use crate::cli::out::Out;
use crate::error::Result;
use crate::names::encode_path;
use crate::policy::unit::{self, Root};
use crate::store::known;
use crate::store::tags::{Definition, Limit};
use edit::{Session, full, none, refused};
use std::path::Path;
pub(super) mod edit;

const LIMITS: [(&str, Limit); 2] = [("no-net", Limit::NoNet), ("no-share", Limit::NoShare)];

fn limit(name: &str) -> Option<Limit> {
    let mut limits = LIMITS.iter();
    limits.find(|(own, _)| *own == name).map(|(_, l)| *l)
}

/// The rule of `store::tags` for the names of custom tags.
fn check_name(name: &str) -> Result<()> {
    let plain = |c| matches!(c, b'a'..=b'z' | b'0'..=b'9' | b'-');
    let closed = ["-", "no-", "allow-"];
    if (1..=32).contains(&name.len())
        && name.bytes().all(plain)
        && !closed.iter().any(|start| name.starts_with(start))
    {
        return Ok(());
    }
    Err(refused("bad_name", vec![("tag", name.into())]))
}

pub fn add(folder: &Path, names: &[String], out: &mut Out) -> Result<u8> {
    let (folder, mut session) = edit::existing(folder)?;
    unit::check(&session.root, &session.grants.clone()?)?;
    for name in names {
        if limit(name).is_none() && !session.root.tags.tags.contains_key(name) {
            check_name(name)?;
            return Err(refused("tag_undefined", vec![("tag", name.clone())]));
        }
    }
    let entry = session
        .find(&folder)
        .map(|at| &session.root.tags.entries[at]);
    let mut tags = entry.map(|entry| entry.tags.clone()).unwrap_or_default();
    let before = tags.len();
    for name in names {
        if !tags.contains(name) {
            tags.push(name.clone());
        }
    }
    if tags.len() > before {
        let at = session.add(&folder)?;
        session.root.tags.entries[at].tags = tags.clone();
        session.settle()?;
        session.save()?;
        session.remember();
    }
    let args = vec![("folder", encode_path(&folder)), ("tags", tags.join(", "))];
    session.finish(out, "tag", "tag_done", args)
}

pub fn define(name: &str, limits: &[String], sandbox: Option<&Path>, out: &mut Out) -> Result<u8> {
    check_name(name)?;
    if let Some(odd) = limits.iter().find(|name| limit(name).is_none()) {
        return Err(refused("not_a_limit", vec![("name", odd.clone())]));
    }
    let mut session = Session::open(place(sandbox)?)?;
    let tags = &mut session.root.tags;
    let old = tags.tags.get(name).cloned();
    let mut new = old.clone().unwrap_or(Definition { limits: vec![] });
    // Only added: a second call must not weaken a tag in use.
    for limit in limits.iter().filter_map(|name| limit(name)) {
        if !new.limits.contains(&limit) {
            new.limits.push(limit);
        }
    }
    let names = LIMITS.iter().filter(|(_, l)| new.limits.contains(l));
    let mut names = names.map(|(n, _)| *n).collect::<Vec<_>>().join(", ");
    if names.is_empty() {
        names = none();
    }
    if old.as_ref() != Some(&new) {
        tags.tags.insert(name.into(), new);
        let used = tags
            .entries
            .iter()
            .any(|e| e.tags.iter().any(|t| t == name));
        session.settle()?;
        session.changed = used;
        session.save()?;
        session.remember();
    }
    let args = vec![("tag", name.into()), ("limits", names)];
    session.finish(out, "tag", "define_done", args)
}

pub fn undefine(name: &str, sandbox: Option<&Path>, out: &mut Out) -> Result<u8> {
    check_name(name)?;
    let mut session = Session::open(place(sandbox)?)?;
    let root = &mut session.root;
    let entries = root.tags.entries.iter();
    let users = entries.filter(|entry| entry.tags.iter().any(|tag| tag == name));
    let users: Vec<String> = users.map(|e| encode_path(&full(root, e))).collect();
    let args = vec![("tag", name.into())];
    if !users.is_empty() {
        let args = vec![("tag", name.into()), ("folders", users.join(", "))];
        return Err(refused("tag_in_use", args));
    }
    if root.tags.tags.remove(name).is_none() {
        return Err(refused("tag_undefined", args));
    }
    session.save()?;
    session.remember();
    session.finish(out, "tag", "undefine_done", args)
}

/// `--in`, else the sandbox around the current folder, else the only known one.
fn place(sandbox: Option<&Path>) -> Result<Root> {
    match unit::find_root(sandbox.unwrap_or(Path::new("."))) {
        Err(error) if error.code == "not_in_sandbox" && sandbox.is_none() => {}
        other => return other,
    }
    if let [only] = known::load()?.as_slice() {
        let root = unit::find_root(only)?;
        if root.path == *only {
            return Ok(root);
        }
    }
    Err(refused("which_sandbox", vec![]))
}

#[cfg(test)]
pub(super) mod tests;
