//! Folders of a sandbox on the disk and their identity.

use super::*;
use rustix::fs::CWD;

/// None if it is gone, no folder, or behind a link.
pub(super) fn open_folder(root: &Root, path: &Path) -> Result<Option<OwnedFd>> {
    // `""` is the root here; no `NO_XDEV`, the identity decides.
    let name = shown(path);
    let resolve = ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_MAGICLINKS;
    let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let mut tries = 1;
    loop {
        match openat2(&root.dir, &name, flags, Mode::empty(), resolve) {
            Ok(dir) => return Ok(Some(dir)),
            Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => return Ok(None),
            Err(Errno::AGAIN) if tries < 32 => tries += 1,
            Err(error) => return Err(io_failed(&full(root, path), error)),
        }
    }
}

/// `Identity::read` with the real path in its errors.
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

/// For a folder that is not listed: without a creation time it can match nothing.
pub(super) fn comparable(read: Result<Identity>) -> Result<Option<Identity>> {
    match read {
        Err(error) if error.code == "bad_filesystem" => Ok(None),
        other => other.map(Some),
    }
}

pub(super) fn same(now: &Identity, ino: &str, btime: &str, fsid: &str) -> bool {
    (&*now.ino, &*now.btime, &*now.fsid) == (ino, btime, fsid)
}

/// The folder a grant names, with its identity; one that cannot be read does not count.
pub(super) fn still_there(grant: &Grant) -> bool {
    let folder = OsString::from_vec(decode(&grant.folder).unwrap_or_default());
    // The path was resolved when it was stored: a link in it now leads to a moved folder.
    let resolve = ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_MAGICLINKS;
    let dir = openat2(CWD, &folder, FOLDER, Mode::empty(), resolve).ok();
    let now = dir.and_then(|dir| Identity::read(dir.as_fd()).ok());
    now.is_some_and(|now| same(&now, &grant.ino, &grant.btime, &grant.fsid))
}
