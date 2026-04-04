//! Resolving and reading for the refusal list.

use crate::error::{Error, Kind, Result};
use crate::names::encode_path;
use rustix::fs::OFlags;
use rustix::io::Errno;
use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::{self, ErrorKind, Read};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// A place on the walk; `true` for a link.
pub(super) type Passed = Vec<(PathBuf, bool)>;

/// Resolves as far as the disk allows and keeps the rest of the text; dangling links count too.
/// `None` if the path leads nowhere. Also the real location of every link passed (`true`)
/// and every folder reached by `..` (`false`), in the order of the walk.
pub(super) fn follow(path: &Path) -> Result<(Option<PathBuf>, Passed)> {
    let parts = |path: &Path| -> Vec<OsString> { path.iter().rev().map(OsString::from).collect() };
    let mut left = parts(path);
    let mut done = PathBuf::from("/");
    let mut closed = Vec::new();
    let mut links = 0;
    while let Some(part) = left.pop() {
        if part == "." {
            continue;
        }
        if part == ".." {
            done.pop();
            // A link in place of the folder left here would move the `..`.
            closed.push((done.clone(), false));
            continue;
        }
        // No file system has such a name.
        if part.len() > 255 {
            return Ok((None, closed));
        }
        let next = done.join(part);
        match std::fs::read_link(&next) {
            // An absolute text starts with the part `/`, which replaces `done`.
            Ok(text) => {
                links += 1;
                closed.push((next, true));
                // More than the kernel, as links in the home path use some up: this only closes more.
                if links > 80 {
                    return Ok((None, closed));
                }
                left.extend(parts(&text));
            }
            // Not a link, not there, or closed to the user: nothing more to resolve.
            Err(error)
                if gone(&error)
                    || endless(&error)
                    || matches!(
                        error.kind(),
                        ErrorKind::InvalidInput | ErrorKind::PermissionDenied
                    ) =>
            {
                done = next;
            }
            Err(error) => return Err(io_failed(&next, error)),
        }
    }
    Ok((Some(done), closed))
}

/// The desktop and templates folders of `user-dirs.dirs`; other lines are ignored.
pub(super) fn user_dirs(bytes: &[u8], home: &Path) -> Vec<PathBuf> {
    let folder = |line: &[u8]| {
        let line = line.trim_ascii_start();
        let line = line
            .strip_prefix(b"XDG_DESKTOP_DIR")
            .or_else(|| line.strip_prefix(b"XDG_TEMPLATES_DIR"))?;
        let line = line.trim_ascii_start().strip_prefix(b"=")?;
        let mut rest = line.trim_ascii_start().strip_prefix(b"\"")?.iter();
        let mut value = Vec::new();
        loop {
            match rest.next()? {
                b'"' => break,
                b'\\' => value.push(*rest.next()?),
                byte => value.push(*byte),
            }
        }
        if let Some(name) = value.strip_prefix(b"$HOME/") {
            value = [home.as_os_str().as_bytes(), b"/", name].concat();
        }
        let path = PathBuf::from(OsString::from_vec(value));
        path.is_absolute().then(|| path.components().collect())
    };
    bytes
        .split(|byte| *byte == b'\n')
        .filter_map(folder)
        .collect()
}

/// At most 1 MiB of a regular file, without waiting.
pub(crate) fn read_small(path: &Path) -> io::Result<Vec<u8>> {
    let flags = OFlags::NONBLOCK | OFlags::NOCTTY;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits() as i32)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("not an ordinary file"));
    }
    let mut bytes = Vec::new();
    file.take((1 << 20) + 1).read_to_end(&mut bytes)?;
    if bytes.len() > 1 << 20 {
        return Err(io::Error::other("larger than 1 MiB"));
    }
    Ok(bytes)
}

/// As typed, made absolute; nothing is resolved.
pub(crate) fn typed(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.into())
}

/// The real path of a folder that did not exist a moment ago; its parent does.
pub(super) fn new_folder(typed: &Path) -> Result<PathBuf> {
    let missing = || unresolved(typed, ErrorKind::NotFound.into());
    let (Some(parent), Some(name)) = (typed.parent(), typed.file_name()) else {
        return Err(missing());
    };
    let parent = std::fs::canonicalize(parent).map_err(|error| unresolved(typed, error))?;
    let real = parent.join(name);
    match std::fs::symlink_metadata(&real) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(real),
        // Another `init` made it meanwhile.
        Ok(meta) if meta.is_dir() => Ok(real),
        // A dangling link, or the parent is a file.
        _ => Err(missing()),
    }
}

pub(crate) fn gone(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

/// A link loop or a path that is too long.
pub(super) fn endless(error: &io::Error) -> bool {
    let code = Errno::from_io_error(error);
    matches!(code, Some(Errno::LOOP | Errno::NAMETOOLONG))
}

/// `not_found`, or `io_failed` if that is not certain.
pub(crate) fn unresolved(path: &Path, error: io::Error) -> Error {
    if gone(&error) {
        let args = vec![("path", encode_path(path))];
        return Error::new(Kind::Refused, "not_found", args);
    }
    io_failed(path, error)
}

pub(crate) fn io_failed(path: &Path, reason: impl ToString) -> Error {
    let args = vec![("path", encode_path(path)), ("reason", reason.to_string())];
    Error::new(Kind::Failed, "io_failed", args)
}
