//! `take-out`: copies named files out of a sandbox, whose content is hostile (ADR 2.8).

use crate::cli::args::Source;
use crate::cli::out::Out;
use crate::error::{Error, Kind, Result};
use crate::names::{encode, encode_path, is_unsafe};
use crate::policy::forbidden::{self, Purpose, io_failed, unresolved};
use crate::policy::unit::{self, Root};
use crate::safe_fs::{copy_new, open_below};
use rustix::fs::{AtFlags, CWD, Mode, OFlags, ResolveFlags, fstat, openat2, statat};
use rustix::io::Errno;
use rustix::process::{Resource, Rlimit, geteuid, getrlimit, setrlimit};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::{OsStr, OsString};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const FOLDER: OFlags = OFlags::PATH.union(OFlags::DIRECTORY).union(OFlags::CLOEXEC);
const NO_LINKS: ResolveFlags = ResolveFlags::NO_SYMLINKS.union(ResolveFlags::NO_MAGICLINKS);

/// One file to copy: `path` below `folder`; `file` is what messages show.
struct Item {
    folder: Rc<OwnedFd>,
    path: PathBuf,
    file: PathBuf,
    name: OsString,
}

fn refusal(file: &Path, reason: impl ToString) -> Error {
    let args = vec![("file", encode_path(file)), ("reason", reason.to_string())];
    Error::new(Kind::Refused, "out_refused", args)
}

/// The names the copies get; nothing is opened for a name that must not arrive.
fn names(files: &[PathBuf], shown: &[PathBuf]) -> Result<Vec<OsString>> {
    let mut seen = HashSet::new();
    let mut names = Vec::with_capacity(files.len());
    for (file, shown) in files.iter().zip(shown) {
        let reason = match file.file_name() {
            None => "it has no file name",
            Some(name) if name.as_bytes().starts_with(b".") => "its name starts with a dot",
            Some(name) if ends_in_desktop(name) => "a .desktop file can start programs",
            Some(name) if name.to_string_lossy().chars().any(is_unsafe) => {
                "its name holds control or text-direction characters"
            }
            Some(name) if !seen.insert(name) => "another file in this command has the same name",
            Some(name) => {
                names.push(name.to_os_string());
                continue;
            }
        };
        return Err(refusal(shown, reason));
    }
    Ok(names)
}

fn ends_in_desktop(name: &OsStr) -> bool {
    name.as_bytes().to_ascii_lowercase().ends_with(b".desktop")
}

/// The destination, which `forbidden::check` has resolved: a link in it now is a swap.
fn open_dest(to: &Path) -> Result<OwnedFd> {
    openat2(CWD, to, FOLDER, Mode::empty(), NO_LINKS).map_err(|error| io_failed(to, error))
}

/// Everything after the policy calls. `step`: 3 sources open, 5 destination open, 6 names free, 7 after a copy.
fn transfer(
    items: &[Item],
    dest: impl FnOnce() -> Result<(PathBuf, OwnedFd)>,
    mut step: impl FnMut(u8),
    out: &mut Out,
) -> Result<u8> {
    let mut sources = Vec::with_capacity(items.len());
    for item in items {
        let source = open_below(item.folder.as_fd(), &item.path).map_err(|error| {
            let argument = || {
                let found = error.args.iter().find(|(name, _)| *name == "reason");
                found.map(|(_, value)| value.clone()).unwrap_or_default()
            };
            refusal(&item.file, error.detail.clone().unwrap_or_else(argument))
        })?;
        let stat = fstat(&source).map_err(|error| refusal(&item.file, error))?;
        sources.push((source, stat.st_size as u64));
    }
    step(3);
    let (to, dir) = dest()?;
    step(5);
    for item in items {
        match statat(&dir, &item.name, AtFlags::SYMLINK_NOFOLLOW) {
            Err(Errno::NOENT) => {}
            Ok(_) => {
                let taken = "this name is already taken in the destination";
                return Err(refusal(&item.file, taken));
            }
            Err(error) => return Err(refusal(&item.file, error)),
        }
    }
    step(6);
    let mut copied: Vec<PathBuf> = Vec::new();
    for (item, (source, size)) in items.iter().zip(&sources) {
        if let Err(error) = copy_new(source.as_fd(), *size, dir.as_fd(), &item.name) {
            report(&copied, out);
            if copied.is_empty() {
                return Err(error);
            }
            let reason = error.args.into_iter().find(|(name, _)| *name == "reason");
            let paths: Vec<&[u8]> = copied.iter().map(|p| p.as_os_str().as_bytes()).collect();
            let args = vec![
                ("file", encode_path(&item.file)),
                ("reason", reason.map(|(_, value)| value).unwrap_or_default()),
                ("files", encode(&paths.join(&b", "[..]))),
            ];
            return Err(Error::new(Kind::Failed, "out_partial", args));
        }
        copied.push(to.join(&item.name));
        step(7);
    }
    let done = vec![
        ("folder", encode_path(&to)),
        ("n", copied.len().to_string()),
    ];
    out.line("out_done", &done);
    report(&copied, out);
    Ok(0)
}

fn report(copied: &[PathBuf], out: &mut Out) {
    let copied: Vec<String> = copied.iter().map(|path| encode_path(path)).collect();
    out.result("take-out", json!({ "copied": copied }));
}

/// The sandbox of `folder`: the first folder from the top that lies in one, by its real path.
/// The answer's path is relative to the root; what was typed after that folder stays unresolved.
fn locate(folder: &Path, file: &Path) -> Result<(Root, PathBuf)> {
    let above: Vec<&Path> = folder.ancestors().collect();
    for prefix in above.into_iter().rev() {
        let real = std::fs::canonicalize(prefix).map_err(|error| unresolved(prefix, error))?;
        match unit::find_root(&real) {
            Ok(root) => {
                let inside = real.strip_prefix(&root.path);
                let typed = folder.strip_prefix(prefix);
                let (Ok(inside), Ok(typed)) = (inside, typed) else {
                    break;
                };
                let below = inside.join(typed).components().collect();
                return Ok((root, below));
            }
            Err(error) if error.code == "not_in_sandbox" => {}
            Err(error) => return Err(error),
        }
    }
    let error = Error::new(Kind::Refused, "not_in_sandbox", vec![]);
    Err(error.because(file.display()))
}

fn open_folder(dir: BorrowedFd<'_>, path: &Path) -> rustix::io::Result<OwnedFd> {
    let path = if path.as_os_str().is_empty() {
        Path::new(".")
    } else {
        path
    };
    let resolve = NO_LINKS | ResolveFlags::BENEATH | ResolveFlags::NO_XDEV;
    let mut tries = 1;
    loop {
        match openat2(dir, path, FOLDER, Mode::empty(), resolve) {
            Err(Errno::AGAIN) if tries < 32 => tries += 1,
            opened => return opened,
        }
    }
}

/// The hidden folder `sub` of the unit that `folder` belongs to, with its root's path and its own.
fn hidden(folder: &Path, sub: &str) -> Result<(PathBuf, PathBuf, OwnedFd)> {
    let typed = std::path::absolute(folder).map_err(|error| unresolved(folder, error))?;
    let (root, below) = locate(&typed, &typed)?;
    let args = || vec![("path", encode_path(&typed))];
    let opened = open_folder(root.dir.as_fd(), &below).map_err(|error| match error {
        Errno::NOENT => Error::new(Kind::Refused, "not_found", args()),
        Errno::NOTDIR => Error::new(Kind::Refused, "not_a_folder", args()),
        Errno::LOOP => refusal(&typed, "a link is on the way"),
        Errno::XDEV => refusal(&typed, "leads out of the folder"),
        error => io_failed(&typed, error),
    })?;
    let real = path_of(&opened, &typed)?;
    let id = unit::unit(&root, &real, &[])?.id;
    let below = PathBuf::from(format!(".crcr/units/{id}/{sub}"));
    let path = root.path.join(&below);
    let home = open_folder(root.dir.as_fd(), &below).map_err(|error| match error {
        Errno::NOENT => unresolved(&path, error.into()),
        error => io_failed(&path, error),
    })?;
    let owner = fstat(&home)
        .map_err(|error| io_failed(&path, error))?
        .st_uid;
    if owner != geteuid().as_raw() {
        let problem = "the home of this folder belongs to another user";
        let args = vec![
            ("root", encode_path(&root.path)),
            ("problem", problem.to_string()),
        ];
        return Err(Error::new(Kind::Refused, "tags_invalid", args));
    }
    Ok((root.path, path, home))
}

/// Where the open `folder` is now, so that `..` in FOLDER is already applied.
fn path_of(folder: &OwnedFd, typed: &Path) -> Result<PathBuf> {
    let link = format!("/proc/self/fd/{}", folder.as_raw_fd());
    let path = std::fs::read_link(link).map_err(|error| io_failed(typed, error))?;
    // `/proc` adds " (deleted)" to a deleted folder, and another folder may have that name.
    let open = fstat(folder).map_err(|error| io_failed(typed, error))?;
    let found = statat(CWD, &path, AtFlags::SYMLINK_NOFOLLOW);
    match found {
        Ok(found) if (found.st_dev, found.st_ino) == (open.st_dev, open.st_ino) => Ok(path),
        _ => Err(refusal(typed, "it was changed while it was checked")),
    }
}

/// Every source stays open until the end, so a call with thousands of files needs them all.
fn raise_file_limit() {
    let limit = getrlimit(Resource::Nofile);
    let all = Rlimit {
        current: limit.maximum,
        maximum: limit.maximum,
    };
    // Without it such a call is refused, and nothing is copied.
    let _ = setrlimit(Resource::Nofile, all);
}

pub fn run(files: &[PathBuf], to: &Path, from: &Source, out: &mut Out) -> Result<u8> {
    raise_file_limit();
    let shown: Vec<PathBuf> = files
        .iter()
        .map(|file| match from {
            // An empty FILE has no absolute form and is refused by its name.
            Source::Sandbox => std::path::absolute(file).unwrap_or_else(|_| file.clone()),
            _ => file.clone(),
        })
        .collect();
    let names = names(files, &shown)?;
    let mut roots = BTreeSet::new();
    let mut items = Vec::with_capacity(files.len());
    match from {
        Source::Sandbox => {
            let mut parents = BTreeMap::new();
            for (file, name) in shown.into_iter().zip(names) {
                let parent = file.parent().unwrap_or(&file).to_path_buf();
                if !parents.contains_key(&parent) {
                    let (root, below) = locate(&parent, &file)?;
                    roots.insert(root.path);
                    parents.insert(parent.clone(), (Rc::new(root.dir), below));
                }
                let (folder, below) = &parents[&parent];
                let path = below.join(&name);
                if path.components().any(|part| part.as_os_str() == ".crcr") {
                    return Err(refusal(&file, "crcr keeps its own data there"));
                }
                items.push(Item {
                    folder: folder.clone(),
                    path,
                    file,
                    name,
                });
            }
        }
        Source::Home(folder) | Source::ProtonHome(folder) => {
            let sub = match from {
                Source::ProtonHome(_) => "proton/pfx/drive_c/users/steamuser",
                _ => "home",
            };
            let (root, home, opened) = hidden(folder, sub)?;
            roots.insert(root);
            let opened = Rc::new(opened);
            for (path, name) in files.iter().zip(names) {
                items.push(Item {
                    folder: opened.clone(),
                    path: path.clone(),
                    file: home.join(path),
                    name,
                });
            }
        }
    }
    let dest = || {
        let mut real = None;
        for root in &roots {
            let checked = forbidden::check(to, Purpose::TakeOut, Some(root))?;
            if real.as_ref().is_some_and(|earlier| *earlier != checked) {
                return Err(io_failed(to, "it changed while it was checked"));
            }
            real = Some(checked);
        }
        // The parser gives at least one file, so there is a root.
        let real = real.ok_or_else(|| io_failed(to, "no file was named"))?;
        for (item, root) in items
            .iter()
            .flat_map(|item| roots.iter().map(move |r| (item, r)))
        {
            forbidden::check_new(&real.join(&item.name), root)?;
        }
        let dir = open_dest(&real)?;
        Ok((real, dir))
    };
    transfer(&items, dest, |_| {}, out)
}

#[cfg(test)]
mod tests;
