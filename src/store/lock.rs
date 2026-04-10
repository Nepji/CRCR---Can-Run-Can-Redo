//! Order: the root's `lock`, then `running` (never waits), then `.lock` of the config folder.
//! `grants` and `known` never take a root's lock, so the reverse order cannot arise.
//! A lock is released only by closing: the keeper holds a copy of the descriptor.
use super::atomic::{io_failed, shown};
use crate::error::{Error, Kind, Result};
use rustix::fs::{CWD, FlockOperation, Mode, OFlags, flock, fstat, mkdirat, openat};
use rustix::io::Errno;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(20);

/// `lock` or `running`; released when dropped.
#[derive(Debug)]
pub struct Lock {
    pub file: OwnedFd,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    Shared,
    Exclusive,
}

/// Creates and returns the runtime folder of a root.
pub fn runtime(root: BorrowedFd<'_>) -> Result<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    runtime_in(base.as_deref(), root)
}

fn runtime_in(base: Option<&Path>, root: BorrowedFd<'_>) -> Result<PathBuf> {
    // Rebuilt from its parts: a trailing slash would follow a symlink.
    let base: PathBuf = base
        .filter(|base| base.is_absolute())
        .ok_or_else(no_runtime_dir)?
        .components()
        .collect();
    let stat = fstat(root).map_err(|error| io_failed(&shown(root), error))?;
    let name = format!("{:x}-{:x}", stat.st_dev, stat.st_ino);
    let top = private(CWD, &base)?;
    let crcr = make(top.as_fd(), "crcr")?;
    make(crcr.as_fd(), &name)?;
    Ok(base.join("crcr").join(name))
}

fn no_runtime_dir() -> Error {
    Error::new(Kind::System, "no_runtime_dir", vec![])
}

/// A real folder of the user with mode 0700.
fn private(parent: BorrowedFd<'_>, path: &Path) -> Result<OwnedFd> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let dir = openat(parent, path, flags, Mode::empty())
        .map_err(|error| no_runtime_dir().because(error))?;
    let stat = fstat(&dir).map_err(|error| no_runtime_dir().because(error))?;
    if stat.st_uid != rustix::process::geteuid().as_raw() || stat.st_mode & 0o777 != 0o700 {
        return Err(no_runtime_dir());
    }
    Ok(dir)
}

pub(crate) fn make(parent: BorrowedFd<'_>, name: &str) -> Result<OwnedFd> {
    match mkdirat(parent, name, Mode::RWXU) {
        Ok(()) | Err(Errno::EXIST) => private(parent, Path::new(name)),
        Err(error) => Err(io_failed(&shown(parent).join(name), error)),
    }
}

/// Close-on-exec from `open` on: another thread may start a child at any time.
fn open(dir: BorrowedFd<'_>, name: &str) -> Result<OwnedFd> {
    let flags = OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    openat(dir, name, flags, Mode::RUSR | Mode::WUSR)
        .map_err(|error| io_failed(&shown(dir).join(name), error))
}

/// Waits at most 20 s, then `busy`.
pub fn lock(runtime: BorrowedFd<'_>) -> Result<Lock> {
    take(runtime, "lock", WAIT)
}

/// An exclusive lock on `name` in `dir`.
pub(crate) fn take(dir: BorrowedFd<'_>, name: &str, wait: Duration) -> Result<Lock> {
    let file = open(dir, name)?;
    let end = Instant::now() + wait;
    loop {
        match flock(&file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => return Ok(Lock { file }),
            Err(Errno::WOULDBLOCK) if Instant::now() < end => {
                thread::sleep(Duration::from_millis(50));
            }
            Err(Errno::WOULDBLOCK) => return Err(Error::new(Kind::Refused, "busy", vec![])),
            Err(error) => return Err(io_failed(&shown(dir).join(name), error)),
        }
    }
}

/// Never waits; None if somebody else holds it.
pub fn running(runtime: BorrowedFd<'_>, hold: Hold) -> Result<Option<Lock>> {
    let file = open(runtime, "running")?;
    let operation = match hold {
        Hold::Shared => FlockOperation::NonBlockingLockShared,
        Hold::Exclusive => FlockOperation::NonBlockingLockExclusive,
    };
    match flock(&file, operation) {
        Ok(()) => Ok(Some(Lock { file })),
        Err(Errno::WOULDBLOCK) => Ok(None),
        Err(error) => Err(io_failed(&shown(runtime).join("running"), error)),
    }
}

#[cfg(test)]
mod tests;
