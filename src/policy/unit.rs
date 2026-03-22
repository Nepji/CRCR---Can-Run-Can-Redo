//! Which sandbox and unit a path belongs to, and what applies there (ADR 2.3).

use crate::error::{Error, Kind, Result, Warning};
use crate::names::{decode, encode_path, is_unsafe};
use crate::policy::forbidden::{self, Host, Purpose, io_failed, typed, unresolved};
use crate::store::grants::Grant;
use crate::store::identity::Identity;
use crate::store::tags::{self, Entry, Limit, Tags};
use rustix::fs::{AtFlags, Mode, OFlags, ResolveFlags, openat, openat2, statat};
use rustix::io::Errno;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStringExt;
use std::path::{Component, Path, PathBuf};
mod disk;
use disk::{comparable, identity, open_folder, same};
#[derive(Debug)]
pub struct Root {
    pub path: PathBuf,
    pub dir: OwnedFd,
    pub tags: Tags,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Active {
    pub limit: Limit,
    pub from: PathBuf,
    pub via: Option<String>,
}
#[derive(Debug, Clone)]
pub struct Unit {
    /// Relative to the root.
    pub folder: PathBuf,
    pub id: String,
    pub limits: Vec<Active>,
    pub access: Option<Grant>,
    pub engine_windows: Option<String>,
    pub warnings: Vec<Warning>,
}
/// Rules 1-3 of ADR 2.3; loads the file but does not match its entries.
pub fn find_root(path: &Path) -> Result<Root> {
    find_root_in(path, &Host::load(false)?, |_| {})
}

const FOLDER: OFlags = OFlags::PATH
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// `step` is called after resolving and after the walk.
fn find_root_in(path: &Path, host: &Host, mut step: impl FnMut(u8)) -> Result<Root> {
    let refused = |code, args| Err(Error::new(Kind::Refused, code, args));
    let path = typed(path);
    let real = std::fs::canonicalize(&path).map_err(|error| unresolved(&path, error))?;
    step(1);
    // Down through descriptors: what was looked at is what `Root.dir` holds.
    let mut at = PathBuf::from("/");
    let mut dir = rustix::fs::open("/", FOLDER, Mode::empty()).map_err(|e| io_failed(&at, e))?;
    let mut found: Option<(PathBuf, OwnedFd)> = None;
    let mut names = real.iter().skip(1).peekable();
    loop {
        let marked = match statat(&dir, ".crcr", AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => true,
            Err(Errno::NOENT) => false,
            Err(error) => return Err(io_failed(&at.join(".crcr"), error)),
        };
        if marked && found.is_some() {
            return refused("nested_crcr", vec![("folder", encode_path(&at))]);
        }
        let next = names.next();
        if next.is_some_and(|name| name == ".crcr") {
            return refused("not_in_sandbox", vec![]);
        }
        let opened = next.map(|name| (name, openat(&dir, name, FOLDER, Mode::empty())));
        let below = match opened {
            None => None,
            Some((name, Ok(below))) => Some((name, below)),
            Some((name, Err(error))) => {
                // The last name may be a file, but no link: that is new since `canonicalize`.
                let file = error == Errno::NOTDIR
                    && names.peek().is_none()
                    && statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW).is_ok_and(|stat| {
                        !rustix::fs::FileType::from_raw_mode(stat.st_mode).is_symlink()
                    });
                if !file {
                    return Err(io_failed(&at.join(name), error));
                }
                None
            }
        };
        let Some((name, below)) = below else {
            if marked {
                found = Some((at, dir));
            }
            break;
        };
        let above = std::mem::replace(&mut dir, below);
        if marked {
            found = Some((at.clone(), above));
        }
        at.push(name);
    }
    step(2);
    let Some((path, dir)) = found else {
        return refused("not_in_sandbox", vec![]);
    };
    forbidden::check_in(&path, Purpose::SandboxRoot, Some(&path), host, || {})?;
    let tags = tags::load(dir.as_fd())?;
    Ok(Root { path, dir, tags })
}

/// Rule 4, the only gate for it: every entry, every tag, and every grant in the root.
pub fn check(root: &Root, grants: &[Grant]) -> Result<()> {
    for entry in &root.tags.entries {
        if open_entry(root, entry)?.is_none() {
            let folder = full(root, &listed(root, entry)?);
            let args = vec![
                ("folder", encode_path(&folder)),
                ("root", encode_path(&root.path)),
            ];
            return Err(Error::new(Kind::Refused, "tags_lost", args));
        }
    }
    let mut paths = Vec::new();
    for entry in &root.tags.entries {
        let path = listed(root, entry)?;
        check_tags(root, &path, entry)?;
        paths.push(path);
    }
    for grant in grants {
        let folder = PathBuf::from(OsString::from_vec(
            decode(&grant.folder).unwrap_or_default(),
        ));
        let Ok(path) = folder.strip_prefix(&root.path) else {
            continue;
        };
        if paths.iter().any(|listed| listed == path) {
            continue;
        }
        let Some(dir) = open_folder(root, path)? else {
            continue;
        };
        let now = comparable(identity(&dir, &folder))?;
        if now.is_some_and(|now| same(&now, &grant.ino, &grant.btime, &grant.fsid)) {
            let args = vec![("folder", grant.folder.clone())];
            return Err(Error::new(Kind::Refused, "access_unlisted", args));
        }
    }
    Ok(())
}

/// Rule 5. `path` is resolved and lies in the root. Does not replace `check`.
pub fn unit(root: &Root, path: &Path, grants: &[Grant]) -> Result<Unit> {
    let plain = |part: Component| matches!(part, Component::Normal(name) if name != ".crcr");
    let path = path.strip_prefix(&root.path).ok();
    let Some(path) = path.filter(|path| path.components().all(plain)) else {
        return Err(Error::new(Kind::Refused, "not_in_sandbox", vec![]));
    };
    // The listed folders above the path, outermost first; the root is always one.
    let mut above = Vec::new();
    for entry in &root.tags.entries {
        let folder = listed(root, entry)?;
        if path.starts_with(&folder) {
            check_tags(root, &folder, entry)?;
            above.push((folder, entry));
        }
    }
    above.sort_by_key(|(folder, _)| folder.components().count());
    let Some((folder, entry)) = above.last() else {
        return Err(invalid(root, "the root is not listed".into()));
    };
    second_names(root, path, &above)?;
    let (access, dropped) = access(root, folder, entry, grants)?;
    let warnings = dropped.map(|grant| Warning {
        code: "access_dropped",
        args: vec![
            ("folder", encode_path(&full(root, folder))),
            ("path", grant.path.clone()),
        ],
    });
    let limits = [Limit::NoNet, Limit::NoShare].into_iter();
    let mut engine = above.iter().rev();
    Ok(Unit {
        folder: shown(folder),
        id: entry.id.clone(),
        limits: limits
            .filter_map(|limit| active(root, &above, limit))
            .collect(),
        access: access.cloned(),
        engine_windows: engine.find_map(|(_, entry)| entry.engine_windows.clone()),
        warnings: warnings.into_iter().collect(),
    })
}

/// The entry's folder; None if it is gone or has another identity.
pub fn open_entry(root: &Root, entry: &Entry) -> Result<Option<OwnedFd>> {
    let path = listed(root, entry)?;
    let Some(dir) = open_folder(root, &path)? else {
        return Ok(None);
    };
    let now = identity(&dir, &full(root, &path))?;
    Ok(same(&now, &entry.ino, &entry.btime, &entry.fsid).then_some(dir))
}

/// The grants that belong to the entry, valid or dropped.
pub fn grants_of<'a>(root: &Root, entry: &Entry, grants: &'a [Grant]) -> Result<Vec<&'a Grant>> {
    let path = encode_path(&full(root, &listed(root, entry)?));
    let mut found = Vec::new();
    for grant in grants {
        if belongs(root, entry, &path, grant)? {
            found.push(grant);
        }
    }
    Ok(found)
}

/// `path` is the full path of the entry in `%XX` form.
fn belongs(root: &Root, entry: &Entry, path: &str, grant: &Grant) -> Result<bool> {
    let here = grant.folder == path;
    if grant.id == entry.id {
        // The entries of a copy hold the identities of the original until they are renewed.
        return Ok(here
            || !disk::still_there(grant)
            || fits(grant, entry) && open_entry(root, entry)?.is_some());
    }
    // A folder that was moved away and is still listed keeps its grant.
    let moved = || root.tags.entries.iter().any(|other| other.id == grant.id);
    Ok(here && (fits(grant, entry) || !moved()))
}

fn fits(grant: &Grant, entry: &Entry) -> bool {
    (&grant.ino, &grant.btime, &grant.fsid) == (&entry.ino, &entry.btime, &entry.fsid)
}

/// The listed folders with a grant, valid or dropped, relative to the root (ADR 3.2).
pub fn flagged(root: &Root, grants: &[Grant]) -> Result<Vec<PathBuf>> {
    let mut folders = Vec::new();
    for entry in &root.tags.entries {
        if !grants_of(root, entry, grants)?.is_empty() {
            folders.push(shown(&listed(root, entry)?));
        }
    }
    Ok(folders)
}

/// The grant that applies, or the one to warn about.
fn access<'a>(
    root: &Root,
    folder: &Path,
    entry: &Entry,
    grants: &'a [Grant],
) -> Result<(Option<&'a Grant>, Option<&'a Grant>)> {
    let path = encode_path(&full(root, folder));
    let own = grants.iter().find(|grant| grant.folder == path);
    let own = match own {
        Some(grant) if belongs(root, entry, &path, grant)? => own,
        _ => None,
    };
    // The id alone also warns a copy whose original still exists.
    let named = own.or_else(|| grants.iter().find(|grant| grant.id == entry.id));
    if own.is_some_and(|grant| fits(grant, entry)) && open_entry(root, entry)?.is_some() {
        return Ok((own, None));
    }
    Ok((None, named))
}

/// Where a limit comes from: the outermost folder, a direct tag before a custom one.
fn active(root: &Root, above: &[(PathBuf, &Entry)], limit: Limit) -> Option<Active> {
    let brings = |name: &&String| {
        let custom = root.tags.tags.get(*name);
        custom.is_some_and(|definition| definition.limits.contains(&limit))
    };
    above.iter().find_map(|(folder, entry)| {
        let direct = entry.tags.iter().any(|name| built_in(name) == Some(limit));
        let via = entry.tags.iter().find(brings).filter(|_| !direct);
        (direct || via.is_some()).then(|| Active {
            limit,
            from: shown(folder),
            via: via.cloned(),
        })
    })
}

fn built_in(name: &str) -> Option<Limit> {
    match name {
        "no-net" => Some(Limit::NoNet),
        "no-share" => Some(Limit::NoShare),
        _ => None,
    }
}

fn check_tags(root: &Root, folder: &Path, entry: &Entry) -> Result<()> {
    let known = |name: &&String| built_in(name).is_some() || root.tags.tags.contains_key(*name);
    let Some(tag) = entry.tags.iter().find(|name| !known(name)) else {
        return Ok(());
    };
    let args = vec![
        ("tag", tag.clone()),
        ("folder", encode_path(&full(root, folder))),
    ];
    Err(Error::new(Kind::Refused, "unknown_tag", args))
}

/// Refuses a listed folder reached under another name: its limits would be lost.
fn second_names(root: &Root, path: &Path, above: &[(PathBuf, &Entry)]) -> Result<()> {
    let mut way: Vec<&Path> = path.ancestors().collect();
    way.reverse();
    for folder in way {
        if above.iter().any(|(listed, _)| listed == folder) {
            continue;
        }
        let Some(dir) = open_folder(root, folder)? else {
            break;
        };
        let Some(now) = comparable(identity(&dir, &full(root, folder)))? else {
            continue;
        };
        let mut entries = root.tags.entries.iter();
        if let Some(entry) = entries.find(|e| same(&now, &e.ino, &e.btime, &e.fsid)) {
            let name = encode_path(folder);
            let other = &entry.path;
            let problem = format!("'{name}' is another name of the listed folder '{other}'");
            return Err(invalid(root, problem));
        }
    }
    Ok(())
}

/// The entry's path relative to the root; empty for the root, so that `starts_with` works.
fn listed(root: &Root, entry: &Entry) -> Result<PathBuf> {
    if entry.path == "." {
        return Ok(PathBuf::new());
    }
    let bytes = decode(&entry.path).filter(|bytes| !bytes.is_empty());
    let odd = || {
        invalid(
            root,
            format!("'{}' is not a path in the sandbox", entry.path),
        )
    };
    bytes
        .map(|bytes| OsString::from_vec(bytes).into())
        .ok_or_else(odd)
}

/// The listed folders and every folder on the way to one, without the root, sorted by parts.
pub fn folders(tags: &Tags) -> Vec<PathBuf> {
    let mut found = BTreeSet::new();
    for entry in tags.entries.iter().filter(|entry| entry.path != ".") {
        let path = PathBuf::from(OsString::from_vec(decode(&entry.path).unwrap_or_default()));
        let way = path.ancestors().filter(|part| !part.as_os_str().is_empty());
        found.extend(way.map(PathBuf::from));
    }
    found.into_iter().collect()
}

/// The path inside the sandbox of an access target that `forbidden::check` resolved (ADR 2.5).
pub fn inside(target: &Path) -> String {
    let name = target.file_name().and_then(|name| name.to_str());
    // Windows programs cannot open such names.
    let odd = |c| is_unsafe(c) || r#"\:*?"<>|"#.contains(c);
    let fits = |name: &&str| !name.contains(odd) && !name.ends_with(['.', ' ']);
    format!("/access/{}", name.filter(fits).unwrap_or("shared"))
}

/// `.` for the root.
fn shown(folder: &Path) -> PathBuf {
    if folder.as_os_str().is_empty() {
        ".".into()
    } else {
        folder.into()
    }
}

/// Without the slash that joining an empty path leaves.
fn full(root: &Root, folder: &Path) -> PathBuf {
    root.path.join(folder).components().collect()
}

fn invalid(root: &Root, problem: String) -> Error {
    let args = vec![
        ("root", encode_path(&root.path)),
        ("problem", problem.chars().take(200).collect()),
    ];
    Error::new(Kind::Refused, "tags_invalid", args)
}

#[cfg(test)]
mod tests;
