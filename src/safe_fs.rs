//! The only code that opens, copies and deletes sandbox content (ADR 2.8). That content is hostile.

use crate::error::{Error, Kind, Result};
use crate::names::encode_path;
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, RenameFlags, ResolveFlags};
use rustix::fs::{chmod, fchmod, fstat, openat, openat2, renameat_with, unlinkat};
use rustix::io::Errno;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::FileExt;
use std::path::Path;

/// No link, no way out of the folder, no other mount.
const RESOLVE: ResolveFlags = ResolveFlags::BENEATH
    .union(ResolveFlags::NO_SYMLINKS)
    .union(ResolveFlags::NO_MAGICLINKS)
    .union(ResolveFlags::NO_XDEV);

/// `path` below `dir`, for display only.
fn shown(dir: BorrowedFd<'_>, path: &Path) -> String {
    let link = format!("/proc/self/fd/{}", dir.as_raw_fd());
    let folder = std::fs::read_link(&link).unwrap_or_else(|_| link.into());
    encode_path(&folder.join(path))
}

fn io_failed(dir: BorrowedFd<'_>, path: &Path, reason: impl ToString) -> Error {
    let args = vec![("path", shown(dir, path)), ("reason", reason.to_string())];
    Error::new(Kind::Failed, "io_failed", args)
}

fn plain(name: &OsStr) -> io::Result<()> {
    if matches!(name.as_bytes(), b"" | b"." | b"..") || name.as_bytes().contains(&b'/') {
        return Err(io::Error::other("not a plain name"));
    }
    Ok(())
}

/// Opens a regular file below `dir`; no link anywhere on the way.
pub fn open_below(dir: BorrowedFd<'_>, path: &Path) -> Result<OwnedFd> {
    let refused = |code, why| {
        let args = vec![("path", shown(dir, path))];
        Error::new(Kind::Refused, code, args).because(why)
    };
    // Non-blocking: a FIFO or a leased file must not hang the command.
    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
    let mut tries = 1;
    let opened = loop {
        match openat2(dir, path, flags, Mode::empty(), RESOLVE) {
            Err(Errno::AGAIN) if tries < 32 => tries += 1,
            opened => break opened,
        }
    };
    let file = opened.map_err(|error| match error {
        Errno::NOENT | Errno::NOTDIR => refused("not_found", "does not exist"),
        Errno::LOOP => refused("not_a_file", "a link is on the way"),
        Errno::XDEV => refused("not_a_file", "leads out of the folder"),
        Errno::NXIO => refused("not_a_file", "not an ordinary file"),
        error => io_failed(dir, path, error),
    })?;
    let stat = fstat(&file).map_err(|error| io_failed(dir, path, error))?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
        return Err(refused("not_a_file", "not an ordinary file"));
    }
    Ok(file)
}

/// Copies at most `size` bytes into a new file `name` in `dir`; never overwrites, removes its own `.part` on failure.
pub fn copy_new(from: BorrowedFd<'_>, size: u64, dir: BorrowedFd<'_>, name: &OsStr) -> Result<()> {
    let copy = || -> io::Result<()> {
        plain(name)?;
        let mut random = [0; 16];
        File::open("/dev/urandom")?.read_exact(&mut random)?;
        let part = format!(".crcr-{:032x}.part", u128::from_ne_bytes(random));
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let to = File::from(openat(dir, &part, flags, Mode::RUSR | Mode::WUSR)?);
        let done = fill(from, size, to).and_then(|()| {
            Ok(renameat_with(
                dir,
                &part,
                dir,
                name,
                RenameFlags::NOREPLACE,
            )?)
        });
        if done.is_err() {
            // The first error is the one to report.
            let _ = unlinkat(dir, &part, AtFlags::empty());
        }
        done
    };
    copy().map_err(|error| io_failed(dir, Path::new(name), error))
}

fn fill(from: BorrowedFd<'_>, size: u64, mut to: File) -> io::Result<()> {
    let from = File::from(from.try_clone_to_owned()?);
    let mut buffer = vec![0; 1 << 16];
    let mut done = 0;
    while done < size {
        let want = (size - done).min(buffer.len() as u64) as usize;
        match from.read_at(&mut buffer[..want], done) {
            Ok(0) => break,
            Ok(read) => {
                to.write_all(&buffer[..read])?;
                done += read as u64;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    fchmod(&to, Mode::from_raw_mode(0o644))?;
    to.sync_all()
}

/// A folder that is being deleted.
struct Level {
    name: OsString,
    id: (u64, u64),
    left: Vec<OsString>,
}

/// Deletes `name` in `dir` with its contents; links are removed, never entered.
pub fn remove_tree(dir: BorrowedFd<'_>, name: &OsStr) -> Result<()> {
    remove(dir, name).map_err(|error| io_failed(dir, Path::new(name), error))
}

// A loop with one open folder: a hostile tree is deeper than the stack and the descriptor limit.
fn remove(dir: BorrowedFd<'_>, name: &OsStr) -> io::Result<()> {
    plain(name)?;
    let mut top = Some(name.to_os_string());
    let mut levels: Vec<Level> = Vec::new();
    // The folder of the last level; `dir` if there is none.
    let mut current: Option<OwnedFd> = None;
    loop {
        let here = current.as_ref().map_or(dir, AsFd::as_fd);
        let next = match levels.last_mut() {
            Some(level) => level.left.pop(),
            None => top.take(),
        };
        if let Some(name) = next {
            match unlinkat(here, &name, AtFlags::empty()) {
                Ok(()) | Err(Errno::NOENT) => {}
                Err(Errno::ISDIR) => {
                    let (folder, level) = enter(here, name)?;
                    levels.push(level);
                    current = Some(folder);
                }
                Err(error) => return Err(error.into()),
            }
        } else {
            let Some(done) = levels.pop() else {
                return Ok(());
            };
            current = match levels.last() {
                Some(parent) => Some(up(here, parent.id)?),
                None => None,
            };
            let parent = current.as_ref().map_or(dir, AsFd::as_fd);
            match unlinkat(parent, &done.name, AtFlags::REMOVEDIR) {
                Ok(()) | Err(Errno::NOENT) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
}

/// Opens the folder `name` for reading and reads all its names.
fn enter(parent: BorrowedFd<'_>, name: OsString) -> io::Result<(OwnedFd, Level)> {
    let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let path = openat2(parent, &name, flags, Mode::empty(), RESOLVE).map_err(|error| {
        if error == Errno::XDEV {
            io::Error::other("another file system is mounted here")
        } else {
            error.into()
        }
    })?;
    let stat = fstat(&path)?;
    // A program can take the rights away and so make its rubbish undeletable.
    if stat.st_uid == rustix::process::geteuid().as_raw() && stat.st_mode & 0o700 != 0o700 {
        chmod(format!("/proc/self/fd/{}", path.as_raw_fd()), Mode::RWXU)?;
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let folder = openat(&path, ".", flags, Mode::empty())?;
    let mut left = Vec::new();
    for entry in Dir::read_from(&folder)? {
        let entry = entry?;
        let entry = entry.file_name().to_bytes();
        if entry != b"." && entry != b".." {
            left.push(OsString::from_vec(entry.to_vec()));
        }
    }
    let id = (stat.st_dev, stat.st_ino);
    Ok((folder, Level { name, id, left }))
}

/// The parent of `current`, only if it is still the folder we came from.
fn up(current: BorrowedFd<'_>, expected: (u64, u64)) -> io::Result<OwnedFd> {
    let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let parent = openat(current, "..", flags, Mode::empty())?;
    let stat = fstat(&parent)?;
    if (stat.st_dev, stat.st_ino) != expected {
        return Err(io::Error::other(
            "the folder was moved while it was deleted",
        ));
    }
    Ok(parent)
}

#[cfg(test)]
mod tests;
