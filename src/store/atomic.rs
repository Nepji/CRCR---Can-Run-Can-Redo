use crate::error::{Error, Kind, Result};
use crate::names::encode_path;
use rustix::fs::{FileType, Mode, OFlags, fstat, fsync, openat, renameat, unlinkat};
use rustix::io::Errno;
use serde::{Serialize, de::DeserializeOwned};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};

const LIMIT: usize = 1 << 20;

/// 32 hex digits from `/dev/urandom`.
pub fn random() -> std::io::Result<String> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(format!("{:032x}", u128::from_ne_bytes(bytes)))
}

/// Writes `name` in `dir` as in ADR 3.1, "Writing".
pub fn write(dir: BorrowedFd<'_>, name: &str, bytes: &[u8]) -> Result<()> {
    write_with(dir, name, bytes, |_| {})
}

/// `step` is called after create, write, `fsync`, rename and folder `fsync`.
fn write_with(
    dir: BorrowedFd<'_>,
    name: &str,
    bytes: &[u8],
    mut step: impl FnMut(u8),
) -> Result<()> {
    let failed = |reason: std::io::Error| io_failed(&shown(dir).join(name), reason);
    let stem = name.strip_suffix(".toml").unwrap_or(name);
    let temporary = format!(".{stem}.{}", random().map_err(failed)?);
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mode = Mode::RUSR | Mode::WUSR;
    let mut file =
        File::from(openat(dir, &temporary, flags, mode).map_err(|error| failed(error.into()))?);
    step(1);
    let moved = (|| {
        file.write_all(bytes)?;
        step(2);
        file.sync_all()?;
        step(3);
        Ok(renameat(dir, &temporary, dir, name)?)
    })();
    if let Err(error) = moved {
        // Best effort: the write error is the one to report.
        let _ = unlinkat(dir, &temporary, rustix::fs::AtFlags::empty());
        return Err(failed(error));
    }
    step(4);
    fsync(dir).map_err(|error| failed(error.into()))?;
    step(5);
    Ok(())
}

/// The path of a descriptor, for display only.
pub(super) fn shown(fd: BorrowedFd<'_>) -> PathBuf {
    std::fs::read_link(format!("/proc/self/fd/{}", fd.as_raw_fd())).unwrap_or_default()
}

pub(super) fn io_failed(path: &Path, reason: impl std::fmt::Display) -> Error {
    let args = vec![("path", encode_path(path)), ("reason", reason.to_string())];
    Error::new(Kind::Failed, "io_failed", args)
}

/// A check of a file; the error says what is wrong.
pub(super) type Check<T = (), E = String> = std::result::Result<T, E>;

/// Why a file cannot be used.
#[derive(Debug)]
pub(super) enum Bad {
    Missing,
    Problem(String),
}

impl From<Errno> for Bad {
    fn from(error: Errno) -> Bad {
        match error {
            Errno::NOENT => Bad::Missing,
            other => Bad::Problem(std::io::Error::from(other).to_string()),
        }
    }
}

pub(super) fn owned(uid: u32, mode: u32, euid: u32, what: &str) -> Check {
    if uid != euid {
        Err(format!("{what} belongs to another user"))
    } else if mode & 0o022 != 0 {
        Err(format!("{what} is writable by others"))
    } else {
        Ok(())
    }
}

fn check_owner(fd: &OwnedFd, what: &str) -> Check<FileType, Bad> {
    let stat = fstat(fd)?;
    let euid = rustix::process::geteuid().as_raw();
    owned(stat.st_uid, stat.st_mode, euid, what).map_err(Bad::Problem)?;
    Ok(FileType::from_raw_mode(stat.st_mode))
}

/// A folder of the user that nobody else can write to.
pub(super) fn open_dir(parent: BorrowedFd<'_>, path: &Path, what: &str) -> Check<OwnedFd, Bad> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let dir = openat(parent, path, flags, Mode::empty()).map_err(|error| match error {
        Errno::NOTDIR | Errno::LOOP => Bad::Problem(format!("{what} is not a real folder")),
        other => other.into(),
    })?;
    check_owner(&dir, what)?;
    Ok(dir)
}

/// The bytes of an ordinary file of the user, at most 1 MiB.
pub(super) fn read(dir: impl AsFd, name: &str) -> Check<Vec<u8>, Bad> {
    let odd = || Bad::Problem(format!("{name} is not an ordinary file"));
    // NONBLOCK: a planted FIFO must not hang the command.
    let flags =
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
    let fd = openat(dir, name, flags, Mode::empty()).map_err(|error| match error {
        Errno::LOOP | Errno::NXIO | Errno::NODEV => odd(),
        other => other.into(),
    })?;
    if check_owner(&fd, name)? != FileType::RegularFile {
        return Err(odd());
    }
    let mut bytes = Vec::new();
    File::from(fd)
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| Bad::Problem(error.to_string()))?;
    if bytes.len() > LIMIT {
        return Err(Bad::Problem("larger than 1 MiB".into()));
    }
    Ok(bytes)
}

/// `schema` comes first, or a newer file would be reported as an unknown key.
pub(super) fn parse<T: DeserializeOwned>(bytes: &[u8]) -> Check<T> {
    let text = std::str::from_utf8(bytes).map_err(|_| "not UTF-8")?;
    let table: toml::Table = toml::from_str(text).map_err(|error| error.message().to_string())?;
    match table.get("schema").and_then(toml::Value::as_integer) {
        Some(1) => toml::from_str(text).map_err(|error| error.message().to_string()),
        Some(other) => Err(format!("schema {other} is not supported")),
        None => Err("schema is missing".into()),
    }
}

/// Ends the problem of a settings file that only a newer `crcr` can read.
pub(super) const NEWER: &str = ": written by a newer crcr";

/// `parse` for a settings file, which marks the problem of a newer one.
pub(super) fn parse_settings<T: DeserializeOwned>(bytes: &[u8]) -> Check<T> {
    parse(bytes).map_err(|problem| {
        let text = std::str::from_utf8(bytes).ok();
        let table = text.and_then(|text| toml::from_str::<toml::Table>(text).ok());
        let schema = table.and_then(|table| table.get("schema")?.as_integer());
        match schema {
            Some(2..) => problem + NEWER,
            _ => problem,
        }
    })
}

/// The text to write, within the limit that `read` has.
pub(super) fn compose(value: &impl Serialize) -> Check<String> {
    let text = toml::to_string(value).map_err(|error| error.to_string())?;
    if text.len() > LIMIT {
        return Err("larger than 1 MiB".into());
    }
    Ok(text)
}

#[cfg(test)]
pub(super) mod tests;
