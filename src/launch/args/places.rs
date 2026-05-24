//! Opening what a launch mounts: no link is followed, and the descriptor goes to `bwrap`.

use super::*;
use rustix::fs::{AtFlags, FileType, Mode, ResolveFlags, fstat, mkdirat, openat, openat2, statat};
use rustix::io::Errno;
use std::os::fd::AsFd;

pub(super) const FOLDER: OFlags = OFlags::PATH.union(OFlags::DIRECTORY);

/// Refuses every link on the way (`LOOP`).
pub(in crate::launch) fn open(
    dir: impl AsFd,
    path: &Path,
    flags: OFlags,
) -> rustix::io::Result<OwnedFd> {
    open_as(dir, path, flags, ResolveFlags::empty())
}

fn open_as(
    dir: impl AsFd,
    path: &Path,
    flags: OFlags,
    more: ResolveFlags,
) -> rustix::io::Result<OwnedFd> {
    let resolve = ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_MAGICLINKS | more;
    let mut tries = 1;
    loop {
        match openat2(&dir, path, flags | OFlags::CLOEXEC, Mode::empty(), resolve) {
            // Something was renamed at the same moment.
            Err(Errno::AGAIN) if tries < 32 => tries += 1,
            other => return other,
        }
    }
}

/// A folder of the root, listed or on the way to a listed one; `.` is the root.
pub(super) fn folder(root: &Root, path: &Path) -> Result<OwnedFd> {
    let entries = &root.tags.entries;
    let name = encode_path(path);
    let full = |path: &Path| root.path.join(path).components().collect::<PathBuf>();
    let lost = |entry: Option<&Entry>| {
        let folder = entry.and_then(|entry| decode(&entry.path));
        let folder = folder.map_or(path.into(), |name| PathBuf::from(OsString::from_vec(name)));
        let args = vec![
            ("folder", encode_path(&full(&folder))),
            ("root", encode_path(&root.path)),
        ];
        Error::new(Kind::Refused, "tags_lost", args)
    };
    if let Some(entry) = entries.iter().find(|entry| entry.path == name) {
        return open_entry(root, entry)?.ok_or_else(|| lost(Some(entry)));
    }
    let below = format!("{name}/");
    match open_as(&root.dir, path, FOLDER, ResolveFlags::BENEATH) {
        Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => {
            Err(lost(entries.iter().find(|e| e.path.starts_with(&below))))
        }
        other => other.map_err(|error| io_failed(&full(path), error)),
    }
}

/// `.crcr/units/<id>/<name>` of the root, made if it is missing.
pub(super) fn unit_place(root: &Root, id: &str, name: &str, kind: FileType) -> Result<OwnedFd> {
    let made = unit_entry(root, id, name, kind, true)?;
    made.ok_or_else(|| io_failed(&root.path.join(".crcr"), "it is gone"))
}

/// The same without making anything; None if it is not there.
pub(super) fn unit_found(
    root: &Root,
    id: &str,
    name: &str,
    kind: FileType,
) -> Result<Option<OwnedFd>> {
    unit_entry(root, id, name, kind, false)
}

fn unit_entry(
    root: &Root,
    id: &str,
    name: &str,
    kind: FileType,
    make: bool,
) -> Result<Option<OwnedFd>> {
    let mut at = root.path.join(".crcr");
    let resolve = ResolveFlags::BENEATH | ResolveFlags::NO_XDEV;
    let enter = |dir: &OwnedFd, name: &str, flags| open_as(dir, Path::new(name), flags, resolve);
    let mut dir = enter(&root.dir, ".crcr", FOLDER).map_err(|error| io_failed(&at, error))?;
    for (part, kind) in [
        ("units", FileType::Directory),
        (id, FileType::Directory),
        (name, kind),
    ] {
        at.push(part);
        let failed = |error: Errno| io_failed(&at, error);
        let made = if !make {
            Ok(())
        } else if kind == FileType::Directory {
            mkdirat(&dir, part, Mode::RWXU)
        } else {
            let new = OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC;
            openat(&dir, part, new, Mode::RUSR | Mode::WUSR).map(drop)
        };
        if let Err(error) = made
            && error != Errno::EXIST
        {
            return Err(failed(error));
        }
        dir = match enter(&dir, part, OFlags::PATH) {
            Err(Errno::NOENT) if !make => return Ok(None),
            entered => entered.map_err(failed)?,
        };
        let stat = fstat(&dir).map_err(failed)?;
        if FileType::from_raw_mode(stat.st_mode) != kind {
            return Err(io_failed(&at, "it has the wrong type"));
        }
        if stat.st_uid != rustix::process::geteuid().as_raw() {
            return Err(io_failed(&at, "it belongs to another user"));
        }
    }
    Ok(Some(dir))
}

/// The target of an access flag, if its path still leads there without a link.
pub(super) fn access(target: &Path) -> Result<OwnedFd> {
    let path = || ("path", encode_path(target));
    let moved = || Error::new(Kind::Refused, "access_moved", vec![path()]);
    let file = open(CWD, target, OFlags::PATH).map_err(|error| match error {
        Errno::LOOP | Errno::NOTDIR => moved(),
        other => unresolved(target, other.into()),
    })?;
    let link = format!("/proc/self/fd/{}", file.as_raw_fd());
    let real = std::fs::read_link(&link).map_err(|error| io_failed(target, error))?;
    if real != target {
        return Err(moved());
    }
    let stat = fstat(&file).map_err(|error| io_failed(target, error))?;
    let kind = FileType::from_raw_mode(stat.st_mode);
    if !matches!(kind, FileType::RegularFile | FileType::Directory) {
        let reason = ("reason", "it is neither a file nor a folder".into());
        let args = vec![path(), reason];
        return Err(Error::new(Kind::Refused, "target_forbidden", args));
    }
    Ok(file)
}

/// Whether the prefix has no entry of this name yet; a link counts and is not followed.
pub(super) fn missing(prefix: &OwnedFd, name: &str) -> bool {
    matches!(
        statat(prefix, name, AtFlags::SYMLINK_NOFOLLOW),
        Err(Errno::NOENT)
    )
}

/// Whether a Proton brings the file that its script locks.
pub(super) fn has_lock(proton: &OwnedFd) -> bool {
    statat(proton, "dist.lock", AtFlags::SYMLINK_NOFOLLOW)
        .is_ok_and(|stat| FileType::from_raw_mode(stat.st_mode).is_file())
}

/// Read from the descriptor that `bwrap` gets; errors name `path`.
pub(super) fn identity(dir: &OwnedFd, path: &Path) -> Result<Identity> {
    Identity::read(dir.as_fd()).map_err(|mut error| {
        for (place, value) in &mut error.args {
            if matches!(*place, "folder" | "path") {
                *value = encode_path(path);
            }
        }
        error
    })
}
