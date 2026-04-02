use crate::cli::out::Out;
use crate::cli::tag::edit::{self, failed, guard, refused};
use crate::error::{Error, Result, Warning};
use crate::names::encode_path;
use crate::policy::forbidden::{self, Purpose, io_failed, typed};
use crate::policy::unit;
use crate::store::tags::{self, Entry, Tags};
use crate::store::{atomic, grants, known};
use rustix::fs::{
    AtFlags, CWD, Mode, OFlags, ResolveFlags, fstat, mkdir, mkdirat, openat, openat2, statat,
    statfs, symlinkat, unlinkat,
};
use rustix::io::Errno;
use serde_json::json;
use std::collections::BTreeMap;
use std::os::fd::{AsFd, OwnedFd};
use std::path::Path;

const TRIAL: &str = ".trial";

pub fn run(folder: &Path, out: &mut Out) -> Result<u8> {
    let folder = typed(folder);
    if marked(&folder)? {
        return again(&folder, out);
    }
    let path = match forbidden::check(&folder, Purpose::SandboxRoot, None) {
        // Another `init` was faster.
        Err(_) if marked(&folder)? => return again(&folder, out),
        other => other?,
    };
    let stat = match statfs(&path) {
        Err(Errno::NOENT) => statfs(path.parent().unwrap_or(&path)),
        other => other,
    };
    let kind = stat.map_err(|error| io_failed(&path, error))?.f_type as u64;
    // FAT and exFAT: no links, no modes, and creation times that change.
    if matches!(kind, 0x4d44 | 0x2011_bab0) {
        return Err(bad_filesystem(&path, kind));
    }
    let made = match mkdir(&path, Mode::from_raw_mode(0o777)) {
        Ok(()) => true,
        Err(Errno::EXIST) => false,
        Err(error) => return Err(io_failed(&path, error)),
    };
    let done = create(&path).map_err(|error| {
        let undone = !made || rustix::fs::rmdir(&path).is_ok();
        if undone { error } else { failed(error) }
    })?;
    if !done {
        return again(&path, out);
    }
    let args = vec![("folder", encode_path(&path))];
    out.line("init_done", &args);
    out.warning(&Warning {
        code: "visible_folder",
        args: vec![],
    });
    out.result("init", json!({}));
    Ok(0)
}

/// Whether anything with the name `.crcr` is there.
fn marked(folder: &Path) -> Result<bool> {
    let marker = folder.join(".crcr");
    match statat(CWD, &marker, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => Ok(true),
        Err(Errno::NOENT | Errno::NOTDIR) => Ok(false),
        Err(error) => Err(io_failed(&marker, error)),
    }
}

fn bad_filesystem(folder: &Path, kind: u64) -> Error {
    let args = vec![
        ("folder", encode_path(folder)),
        ("type", format!("{kind:x}")),
    ];
    refused("bad_filesystem", args)
}

/// `path` is resolved: a link in it is new.
fn open(path: &Path) -> Result<OwnedFd> {
    let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let resolve = ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_MAGICLINKS;
    openat2(CWD, path, flags, Mode::empty(), resolve).map_err(|error| io_failed(path, error))
}

/// Checks a sandbox that is there and adds it to the known ones.
fn again(folder: &Path, out: &mut Out) -> Result<u8> {
    let real = edit::folder(folder)?;
    let dir = open(&real)?;
    // Before reading: another `init` may not be finished.
    let _lock = edit::lock(dir.as_fd())?;
    let root = unit::find_root(&real)?;
    let args = vec![("folder", encode_path(&real))];
    if root.path != real {
        let args = vec![args[0].clone(), ("root", encode_path(&root.path))];
        return Err(refused("nested_root", args));
    }
    unit::check(&root, &grants::load()?)?;
    known::add(&real)?;
    out.line("init_again", &args);
    out.result("init", json!({}));
    Ok(0)
}

/// False if there is a `.crcr` by now. A failure leaves nothing of this call.
fn create(path: &Path) -> Result<bool> {
    let dir = open(path)?;
    let now = edit::identity(&dir, path)?;
    let entry = Entry {
        id: atomic::random().map_err(|error| io_failed(Path::new("/dev/urandom"), error))?,
        path: ".".into(),
        ino: now.ino,
        btime: now.btime,
        fsid: now.fsid,
        tags: vec![],
        engine_windows: None,
    };
    let _lock = edit::lock(dir.as_fd())?;
    let marker = path.join(".crcr");
    let guarded = guard(path, &entry, &grants::load()?, None);
    match statat(&dir, ".crcr", AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => return Ok(false),
        Err(Errno::NOENT) => guarded?,
        Err(error) => return Err(io_failed(&marker, error)),
    }
    mkdirat(&dir, ".crcr", Mode::RWXU).map_err(|error| io_failed(&marker, error))?;
    fill(&dir, path, entry).map_err(|error| {
        // By name and never recursive: only what this call can have made.
        for name in [TRIAL, "tags.toml"] {
            let _ = unlinkat(&dir, Path::new(".crcr").join(name), AtFlags::empty());
        }
        let undone = unlinkat(&dir, ".crcr", AtFlags::REMOVEDIR).is_ok();
        if undone { error } else { failed(error) }
    })?;
    Ok(true)
}

fn fill(dir: &OwnedFd, path: &Path, entry: Entry) -> Result<()> {
    try_out(dir, path)?;
    let tags = Tags {
        schema: 1,
        tags: BTreeMap::new(),
        entries: vec![entry],
    };
    tags::save(dir.as_fd(), &tags)?;
    known::add(path)
}

/// Links and file modes must work here.
fn try_out(dir: &OwnedFd, path: &Path) -> Result<()> {
    let trial = path.join(".crcr").join(TRIAL);
    let io = |error: Errno| io_failed(&trial, error);
    let kind = statfs(path).map_err(io)?.f_type as u64;
    let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let crcr = openat(dir, ".crcr", flags, Mode::empty()).map_err(io)?;
    symlinkat("tags.toml", &crcr, TRIAL).map_err(|error| match error {
        Errno::PERM | Errno::OPNOTSUPP | Errno::NOSYS => bad_filesystem(path, kind),
        error => io(error),
    })?;
    unlinkat(&crcr, TRIAL, AtFlags::empty()).map_err(io)?;
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
    let file = openat(&crcr, TRIAL, flags, Mode::RUSR | Mode::WUSR).map_err(io)?;
    let mode = fstat(&file).map_err(io)?.st_mode & 0o777;
    unlinkat(&crcr, TRIAL, AtFlags::empty()).map_err(io)?;
    if mode != 0o600 {
        return Err(bad_filesystem(path, kind));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
