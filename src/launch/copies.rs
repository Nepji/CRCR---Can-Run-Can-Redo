//! The private copies of `open` (ADR 2.8): one folder per file, deleted when nothing holds it.
use super::keeper;
use crate::error::{Error, Kind, Result};
use crate::policy::forbidden::io_failed;
use crate::safe_fs;
use crate::store::atomic;
use crate::store::lock::{self, Hold, Lock};
use rustix::fs::{AtFlags, CWD, Dir, Mode, OFlags, fstat, mkdirat, openat, unlinkat};
use rustix::io::Errno;
use std::fs::DirBuilder;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Held while a copy is made, until it has its own lock, and while one is deleted.
const ONE: &str = ".lock";
const WAIT: Duration = Duration::from_secs(20);

/// The viewer's folder of one file, held by `lock`.
pub struct Copy {
    pub file: PathBuf,
    pub runtime: OwnedFd,
    pub lock: Lock,
}

/// Where the runtime folder of a folder is; the tests have their own.
type Runtime<'a> = &'a dyn Fn(BorrowedFd<'_>) -> Result<PathBuf>;

/// `XDG_DATA_HOME` if absolute, else `~/.local/share`.
pub(super) fn data() -> Option<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
    let data = data.filter(|data| data.is_absolute());
    data.or_else(|| Some(std::env::home_dir()?.join(".local/share")))
}

/// `from` is resolved. Opens it, makes `<data>/crcr/open/<32 hex>/file/`, locks that folder, then copies.
pub fn make(from: &Path) -> Result<Copy> {
    let data = data().ok_or_else(|| io_failed(from, "there is no home folder"))?;
    make_in(&data, &lock::runtime, from)
}

fn make_in(data: &Path, runtime: Runtime<'_>, from: &Path) -> Result<Copy> {
    // First: what is refused leaves nothing behind.
    let (Some(parent), Some(name)) = (from.parent(), from.file_name()) else {
        let args = vec![("path", crate::names::encode_path(from))];
        return Err(Error::new(Kind::Refused, "not_a_file", args));
    };
    let parent_dir = folder(CWD, parent, OFlags::PATH).map_err(|error| io_failed(parent, error))?;
    let source = safe_fs::open_below(parent_dir.as_fd(), Path::new(name))?;
    let size = fstat(&source)
        .map_err(|error| io_failed(from, error))?
        .st_size as u64;

    let copies = data.join("crcr/open");
    let failed = |error: std::io::Error| io_failed(&copies, error);
    let mut builder = DirBuilder::new();
    builder
        .recursive(true)
        .mode(0o700)
        .create(&copies)
        .map_err(failed)?;
    let open = folder(CWD, &copies, OFlags::RDONLY).map_err(|error| failed(error.into()))?;
    let one = lock::take(open.as_fd(), ONE, WAIT)?;
    let id = atomic::random().map_err(failed)?;
    let new = |dir: BorrowedFd<'_>, name: &str| {
        mkdirat(dir, name, Mode::RWXU)?;
        folder(dir, Path::new(name), OFlags::RDONLY)
    };
    let dir = new(open.as_fd(), &id).map_err(|error| failed(error.into()))?;
    let file = new(dir.as_fd(), "file").map_err(|error| failed(error.into()))?;
    let path = runtime(file.as_fd())?;
    let runtime = folder(CWD, &path, OFlags::RDONLY).map_err(|error| io_failed(&path, error))?;
    let lock = lock::lock(runtime.as_fd())?;
    // Now the copy is seen as in use; a large one must not hold up every other command.
    drop(one);
    safe_fs::copy_new(source.as_fd(), size, file.as_fd(), name)?;
    Ok(Copy {
        file: copies.join(&id).join("file").join(name),
        runtime,
        lock,
    })
}

fn folder(dir: impl AsFd, path: &Path, access: OFlags) -> rustix::io::Result<OwnedFd> {
    let flags = access | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    openat(dir, path, flags, Mode::empty())
}

/// Deletes every copy whose locks are free. Best effort: what cannot be deleted is tried again next time.
pub fn sweep() {
    if let Some(data) = data() {
        sweep_in(&data, &lock::runtime);
    }
}

fn sweep_in(data: &Path, runtime: Runtime<'_>) {
    let Ok(open) = folder(CWD, &data.join("crcr/open"), OFlags::RDONLY) else {
        return;
    };
    let Ok(entries) = Dir::read_from(&open) else {
        return;
    };
    let hex = |byte: &u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    for entry in entries.flatten() {
        let name = entry.file_name().to_bytes();
        if name.len() != 32 || !name.iter().all(hex) {
            continue;
        }
        // Busy: somebody makes a copy or deletes one; the next command comes back to the rest.
        let Ok(_one) = lock::take(open.as_fd(), ONE, WAIT) else {
            return;
        };
        let name = String::from_utf8_lossy(name);
        let _ = delete(open.as_fd(), &name, runtime);
    }
}

/// None: it is in use or cannot be deleted now.
fn delete(open: BorrowedFd<'_>, id: &str, runtime: Runtime<'_>) -> Option<()> {
    // `O_PATH`: a viewer can take the reading right of its folder away.
    let dir = folder(open, Path::new(id), OFlags::PATH).ok()?;
    let file = match folder(&dir, Path::new("file"), OFlags::PATH) {
        Ok(file) => file,
        Err(Errno::NOENT) => return unlinkat(open, id, AtFlags::REMOVEDIR).ok(),
        Err(_) => return None,
    };
    // Without a runtime folder nobody can tell whether the copy is in use.
    // shortcut: another valid `XDG_RUNTIME_DIR` has other locks, so its sweep deletes a copy in use;
    // a lock on the copy itself, held by the keeper, when that matters.
    let path = runtime(file.as_fd()).ok()?;
    let held = folder(CWD, &path, OFlags::RDONLY).ok()?;
    let _lock = lock::take(held.as_fd(), "lock", Duration::ZERO).ok()?;
    let _running = lock::running(held.as_fd(), Hold::Exclusive).ok()??;
    keeper::wait_gone(held.as_fd(), Some(id)).ok()?;
    // First the runtime folder: while the copy exists, no new folder can get its inode and with it this name.
    let above = folder(CWD, path.parent()?, OFlags::RDONLY).ok()?;
    safe_fs::remove_tree(above.as_fd(), path.file_name()?).ok()?;
    safe_fs::remove_tree(open, id.as_ref()).ok()
}

#[cfg(test)]
mod tests;
